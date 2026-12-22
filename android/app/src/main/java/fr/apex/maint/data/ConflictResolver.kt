package fr.apex.maint.data

import kotlinx.serialization.json.*
import java.io.IOException
import java.time.Instant
import java.util.UUID

/**
 * Écrit une ligne du cache. La gamme n'est pas renvoyée par les listes ni par les réponses
 * d'écriture : la dernière gamme reçue du serveur est conservée et réinjectée.
 */
suspend fun MaintDao.saveEntity(actor: Actor, collection: String, item: JsonObject) {
    require(item.text("site_id")?.let { it == actor.siteId } != false) { "Site incohérent" }
    val id = requireNotNull(item.text("id"))
    var value = item
    if (collection == "interventions" || collection == "server_interventions") {
        val checklist = item["checklist"] as? JsonArray
        if (checklist == null) row(actor.scope, "checklists", id)?.let { cached ->
            wire.parseToJsonElement(cached.payload).jsonObject["checklist"]?.let {
                value = JsonObject(item + ("checklist" to it))
            }
        } else if (collection == "server_interventions") cache(listOf(CacheRow(actor.scope, "checklists", id,
            obj("id" to id.j(), "checklist" to checklist).toString())))
    }
    cache(listOf(CacheRow(actor.scope, collection, id, value.toString(), value.text("deleted_at"))))
}

/** La projection et l'invalidation persistante des brouillons partagent la transaction de résolution. */
class ConflictResolver(private val dao: MaintDao, private val api: () -> MaintApi,
    private val transaction: suspend (suspend () -> Unit) -> Unit) {
    private suspend fun cached(actor: Actor, collection: String, id: String): JsonObject? =
        dao.row(actor.scope, collection, id)?.let { wire.parseToJsonElement(it.payload).jsonObject }

    private suspend fun remote(actor: Actor, id: String) =
        api().get("api/interventions/${encode(id)}").checked().objectOrEmpty().also {
            require(it.text("site_id") == actor.siteId && it.text("id") == id) { "Entité hors du site sélectionné" }
        }

    private suspend fun invalidateDrafts(actor: Actor, target: String) =
        dao.saveEntity(actor, "draft_revisions", obj("id" to target.j(), "revision" to UUID.randomUUID().toString().j()))

    /** Passe l'opération refusée en conflit et retire de l'affichage une clôture qui n'a pas eu lieu. */
    suspend fun refused(actor: Actor, op: Operation, failure: ApiFailure) = transaction {
        dao.operation(op.copy(state = "conflict", error = failure.stored(), errorStatus = failure.status))
        val target = op.dependsOn
        if (op.kind == "complete_intervention" && target != null) cached(actor, "server_interventions", target)?.let {
            dao.saveEntity(actor, "interventions",
                LocalProjection.replay(it, dao.operations(actor.scope).filter { next -> next.dependsOn == target }))
        }
    }

    suspend fun resolve(actor: Actor, id: String, retry: Boolean, reviewedVersion: String?) {
        val op = dao.operations(actor.scope).first { it.id == id && it.state == "conflict" }
        val target = op.tempId ?: op.dependsOn
        var gone = false
        val fresh = op.dependsOn?.takeUnless { it.startsWith("temp_") }?.let {
            try { remote(actor, it) }
            catch (failure: ApiFailure) {
                // Intervention supprimée sur le serveur : l'abandon doit rester possible.
                if (retry || failure.status != 404) throw failure
                gone = true
                null
            }
        }
        require(!retry || fresh == null || fresh.text("updated_at") == reviewedVersion) {
            "L’intervention a encore changé. Rechargez et comparez à nouveau."
        }
        transaction {
            if (fresh != null) dao.saveEntity(actor, "server_interventions", fresh)
            if (target != null) invalidateDrafts(actor, target)
            val now = Instant.now().toString()
            if (retry) {
                dao.operation(op.copy(state = "replaced", deletedAt = now))
                // Une coche n'a pas de précondition : sa réponse ne porte aucune version.
                dao.operation(op.copy(id = UUID.randomUUID().toString(), state = "pending", error = null,
                    errorStatus = null, version = if (op.kind == "check_item") null else fresh?.text("updated_at")))
            } else {
                val all = dao.operations(actor.scope)
                // Les sous-interventions créées hors ligne forment une chaîne d'identifiants provisoires.
                val temporary = listOfNotNull(op.tempId).toMutableSet()
                do { val found = temporary.addAll(all.filter { it.dependsOn in temporary }.mapNotNull { it.tempId }) } while (found)
                all.filter { it.id == id || it.dependsOn in temporary || (gone && it.dependsOn == op.dependsOn) }
                    .forEach { dao.operation(it.copy(state = "abandoned", deletedAt = now)) }
                for (removed in temporary + listOfNotNull(op.dependsOn?.takeIf { gone })) {
                    dao.row(actor.scope, "interventions", removed)?.let { dao.cache(listOf(it.copy(deletedAt = now))) }
                }
            }
            // Après l'abandon d'une déclaration, l'intervention provisoire retirée n'est pas reprojetée.
            if ((retry || op.tempId == null) && target != null && fresh != null) {
                dao.saveEntity(actor, "interventions", LocalProjection.replay(fresh,
                    dao.operations(actor.scope).filter { it.dependsOn == target }))
            }
        }
    }

    /**
     * Remplace atomiquement une clôture refusée par la saisie corrigée, avec de nouvelles clés :
     * le serveur mémorise le refus sous l'ancienne. Un temps fourni est envoyé juste avant.
     * Hors ligne, la dernière version serveur connue sert de précondition.
     */
    suspend fun correct(actor: Actor, id: String, input: JsonObject, minutes: Int?) {
        require(actor.can("interventions.edit")) { "Modification non autorisée" }
        val op = dao.operations(actor.scope).first {
            it.id == id && it.state == "conflict" && it.kind == "complete_intervention"
        }
        val target = requireNotNull(op.dependsOn)
        val fresh = if (target.startsWith("temp_")) null else try { remote(actor, target) }
            catch (_: IOException) { null }
        val base = requireNotNull(fresh ?: cached(actor, "server_interventions", target)
            ?: cached(actor, "interventions", target)) { "Rechargez l’intervention avant de corriger" }
        require(base.text("status") in setOf("open", "in_progress") || target.startsWith("temp_")) {
            "L’intervention n’est plus ouverte sur le serveur. Relevez votre saisie puis abandonnez cette opération."
        }
        TerrainRules.inputProblem(input)?.let { throw IllegalArgumentException(it) }
        require(!input.text("solution_report").isNullOrBlank()) { "Renseignez le compte rendu avant de clôturer." }
        require(minutes == null || minutes >= 0) { "Le temps doit être positif" }
        // Seules les opérations encore présentes dans la gamme connue ou réclamées par le serveur partent.
        val known = (base["checklist"] as? JsonArray ?: cached(actor, "checklists", target)?.get("checklist") as? JsonArray)
            ?.mapNotNull { (it as? JsonObject)?.text("id") }
        val required = op.conflictDetails()?.missing.orEmpty().filter { it.kind == "operation" }.map { it.id }.toSet()
        val entries = input.list("checklist").filter { known == null || it.text("id") in known }
        val body = JsonObject(input - "checklist" +
            if (entries.isEmpty()) emptyMap() else mapOf("checklist" to JsonArray(entries)))
        val version = if (target.startsWith("temp_")) null else
            if (fresh == null && base.containsKey("server_updated_at")) base.text("server_updated_at") else base.text("updated_at")
        val missingChecks = required.filter { wanted ->
            (known == null || wanted in known) && entries.none { it.text("id") == wanted && it.text("done") == "true" }
        }
        require(missingChecks.isEmpty()) { "Cochez toutes les opérations obligatoires avant de renvoyer." }
        transaction {
            if (fresh != null) dao.saveEntity(actor, "server_interventions", fresh)
            val at = Instant.now().toString()
            var position = op.position
            if (minutes != null) {
                // L'ordre des envois est préservé en décalant les opérations suivantes.
                dao.operations(actor.scope).filter { it.position > op.position }
                    .forEach { dao.operation(it.copy(position = it.position + 1)) }
                dao.operation(Operation(scope = actor.scope, userId = actor.userId, siteId = actor.siteId,
                    kind = "record_time", url = "/api/interventions/${encode(target)}/technicians/${encode(actor.userId)}/time",
                    method = "PUT", body = obj("duration_minutes" to minutes.j()).toString(), occurredAt = at,
                    dependsOn = target, version = version, position = position))
                position++
            }
            dao.operation(op.copy(state = "replaced", deletedAt = at))
            dao.operation(op.copy(id = UUID.randomUUID().toString(), body = body.toString(), occurredAt = at,
                state = "pending", error = null, errorStatus = null, version = version, position = position))
            invalidateDrafts(actor, target)
            dao.saveEntity(actor, "interventions",
                LocalProjection.replay(base, dao.operations(actor.scope).filter { it.dependsOn == target }))
        }
    }
}
