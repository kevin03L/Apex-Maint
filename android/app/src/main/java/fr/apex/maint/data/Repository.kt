package fr.apex.maint.data

import androidx.room.withTransaction
import kotlinx.serialization.json.*
import java.time.Instant
import java.util.UUID

/** Format du cache : un cache plus ancien impose un instantané complet, sans toucher à la file. */
private const val SNAPSHOT_FORMAT = "2"

/** Le conteneur sérialise ses appels avec la session et le Worker. */
class Repository(raw: MaintDao, cipher: PayloadCipher,
    private val stockConsumption: StockConsumption, private val api: () -> MaintApi,
    private val transaction: suspend (suspend () -> Unit) -> Unit,
    private val protect: suspend (suspend () -> Boolean) -> Unit) {
    constructor(db: MaintDatabase, cipher: PayloadCipher, stockConsumption: StockConsumption, api: () -> MaintApi) :
        this(db.dao(), cipher, stockConsumption, api, { work -> db.withTransaction { work() } }, { migrate ->
            val sql = db.openHelper.writableDatabase
            sql.query("PRAGMA secure_delete=ON").use { it.moveToFirst() }
            if (db.withTransaction { migrate() }) {
                sql.query("PRAGMA wal_checkpoint(TRUNCATE)").use { it.moveToFirst() }
                sql.execSQL("VACUUM")
                sql.query("PRAGMA wal_checkpoint(TRUNCATE)").use { it.moveToFirst() }
            }
        })

    private val dao = EncryptedDao(raw, cipher)
    private val resolver = ConflictResolver(dao, api, transaction)
    private var protected = false
    suspend fun protectCache() {
        if (protected) return
        protect { dao.protectLegacy() }
        transaction { reopenRefusedCompletions() }
        protected = true
    }
    /**
     * Les versions précédentes laissaient à l'écran « clôturée » une clôture refusée. L'affichage est
     * reconstruit depuis la base serveur connue, sans attendre le réseau ; la file n'est pas modifiée.
     */
    private suspend fun reopenRefusedCompletions() {
        dao.allOperations().filter { it.kind == "complete_intervention" && it.state == "conflict" && it.deletedAt == null }
            .forEach { refused ->
                val target = refused.dependsOn ?: return@forEach
                suspend fun cached(collection: String) = dao.row(refused.scope, collection, target)
                    ?.let { wire.parseToJsonElement(it.payload).jsonObject }
                if (cached("interventions")?.text("status") != "completed") return@forEach
                val server = cached("server_interventions")?.takeIf { it.text("status") != "completed" }
                    ?: return@forEach
                val shown = LocalProjection.replay(server, dao.operations(refused.scope).filter { it.dependsOn == target })
                dao.cache(listOf(CacheRow(refused.scope, "interventions", target, shown.toString(),
                    shown.text("deleted_at"))))
            }
    }
    suspend fun collection(actor: Actor, name: String): List<JsonObject> =
        dao.rows(actor.scope, name).map { wire.parseToJsonElement(it.payload).jsonObject }
    suspend fun item(actor: Actor, name: String, id: String): JsonObject? =
        dao.row(actor.scope, name, id)?.let { wire.parseToJsonElement(it.payload).jsonObject }
    suspend fun operations(actor: Actor) = dao.operations(actor.scope)
    suspend fun purge(actor: Actor) {
        require(actor.userId.isNotEmpty())
        transaction { dao.purgeCache(); dao.purgeQueue() }
    }
    private suspend fun save(actor: Actor, collection: String, item: JsonObject) =
        dao.saveEntity(actor, collection, item)
    private suspend fun retireItem(actor: Actor, collection: String, id: String) {
        dao.row(actor.scope, collection, id)?.let { dao.cache(listOf(it.copy(deletedAt = Instant.now().toString()))) }
    }
    private suspend fun reproject(actor: Actor, id: String, server: JsonObject, pending: List<Operation>) =
        save(actor, "interventions", LocalProjection.refreshed(item(actor, "interventions", id), server,
            pending.filter { it.dependsOn == id }))
    suspend fun refresh(actor: Actor) {
        if (!actor.can("interventions.view")) return
        val since = item(actor, "meta", "delta")?.takeIf { it.text("format") == SNAPSHOT_FORMAT }?.text("generated_at")
        val suffix = since?.let { "?since=${encode(it)}" }.orEmpty()
        val result = requireNotNull(api().get("api/offline/snapshot$suffix").checked())
        val snap = wire.decodeFromJsonElement<Snapshot>(result)
        transaction {
            val pending = operations(actor)
            val protected = pending.flatMap { listOfNotNull(it.dependsOn, it.tempId) }.toSet()
            val groups = mapOf("equipments" to snap.equipments, "production_lines" to snap.production_lines,
                "counters" to snap.counters, "parts" to snap.parts, "users" to snap.users,
                "zones" to snap.zones, "failure_causes" to snap.failure_causes)
            groups.forEach { (name, items) ->
                if (snap.full) dao.retire(actor.scope, name, snap.generated_at)
                items.filter { it.text("site_id")?.let { site -> site == actor.siteId } != false }
                    .forEach { save(actor, name, it) }
            }
            collection(actor, "interventions").forEach { old ->
                val id = requireNotNull(old.text("id"))
                if (!id.startsWith("temp_") && id !in snap.intervention_ids && id !in protected) {
                    retireItem(actor, "interventions", id)
                    retireItem(actor, "server_interventions", id)
                }
            }
            snap.interventions.filter { it.text("site_id") == actor.siteId }.forEach { itv ->
                val id = requireNotNull(itv.text("id"))
                val server = JsonObject(itv + mapOf(
                    "technicians" to JsonArray(snap.technicians.filter { it.text("intervention_id") == id }),
                    "server_updated_at" to (itv["updated_at"] ?: JsonNull)))
                save(actor, "server_interventions", server)
                if (id !in protected || itv.text("deleted_at") != null) save(actor, "interventions", server)
                else reproject(actor, id, server, pending)
            }
            save(actor, "meta", obj("id" to "delta".j(), "generated_at" to snap.generated_at.j(),
                "format" to SNAPSHOT_FORMAT.j()))
        }
    }
    suspend fun siteInterventions(actor: Actor) {
        if (!actor.can("interventions.view")) return
        allPages(actor, "api/interventions?site_id=${encode(actor.siteId)}", "interventions")
    }
    suspend fun allPages(actor: Actor, path: String, collection: String) {
        var cursor: String? = null
        val seen = mutableSetOf<String>()
        val received = mutableSetOf<String>()
        do {
            val page = api().get("$path&limit=100" + cursor?.let { "&cursor=${encode(it)}" }.orEmpty()).checked().objectOrEmpty()
            transaction {
                val protected = operations(actor).flatMap { listOfNotNull(it.dependsOn, it.tempId) }.toSet()
                page.list("items").filter { it.text("site_id") == actor.siteId }
                    .forEach {
                        received.add(requireNotNull(it.text("id")))
                        if (collection == "interventions") save(actor, "server_interventions", it)
                        if (it.text("id") !in protected) save(actor, collection, it)
                    }
            }
            cursor = page.text("next_cursor")
            check(cursor == null || seen.add(cursor)) { "Pagination serveur incohérente" }
        } while (cursor != null)
        transaction {
            val protected = operations(actor).flatMap { listOfNotNull(it.dependsOn, it.tempId) }.toSet()
            this@Repository.collection(actor, collection).filter { it.text("id") !in received && it.text("id") !in protected }
                .forEach { retireItem(actor, collection, requireNotNull(it.text("id"))) }
        }
    }
    suspend fun detail(actor: Actor, collection: String, id: String): JsonObject {
        if (id.startsWith("temp_")) return requireNotNull(item(actor, collection, id))
        val result = api().get("api/$collection/${encode(id)}").checked().objectOrEmpty()
        require(result.text("site_id") == actor.siteId) { "Entité hors du site sélectionné" }
        if (collection == "interventions") save(actor, "server_interventions", result)
        val pending = operations(actor)
        if (pending.none { it.dependsOn == id }) { save(actor, collection, result); return result }
        if (collection == "interventions") reproject(actor, id, result, pending)
        return item(actor, collection, id) ?: result
    }
    suspend fun create(actor: Actor, input: JsonObject): String {
        require(actor.can("interventions.create")) { "Création non autorisée" }
        val id = "temp_${UUID.randomUUID()}"
        val at = Instant.now().toString()
        val body = JsonObject(input + mapOf("site_id" to actor.siteId.j(), "reported_at" to at.j(),
            "technician_ids" to JsonArray(listOf(actor.userId.j()))))
        require(TerrainRules.inputProblem(body) == null) { TerrainRules.inputProblem(body).orEmpty() }
        transaction {
            save(actor, "interventions", JsonObject(body + mapOf("id" to id.j(),
                "code" to "Référence provisoire".j(), "status" to (if (input.text("type") == "a_posteriori") "completed" else "open").j(), "updated_at" to at.j(),
                "approval" to (if (actor.can("interventions.edit")) "approved" else "pending").j(),
                "server_updated_at" to JsonNull, "technicians" to JsonArray(listOf(obj(
                    "user_id" to actor.userId.j(), "duration_minutes" to (input["duration_minutes"] ?: JsonNull)))))))
            dao.operation(Operation(scope = actor.scope, userId = actor.userId, siteId = actor.siteId,
                kind = "create_intervention", url = "/api/interventions", method = "POST", body = body.toString(),
                tempId = id, occurredAt = at, position = dao.nextPosition(actor.scope)))
        }
        return id
    }
    suspend fun mutate(actor: Actor, id: String, kind: String, body: JsonObject) {
        require(actor.can("interventions.edit")) { "Modification non autorisée" }
        require(TerrainRules.inputProblem(body) == null) { TerrainRules.inputProblem(body).orEmpty() }
        transaction {
            val old = requireNotNull(item(actor, "interventions", id)) { "Rechargez l’intervention" }
            var sent = QueueProtocol.bodyForActor(actor, kind, body)
            if (kind == "take_intervention" || kind == "complete_intervention")
                require(TerrainRules.approvalProblem(old, actor.role) == null) { TerrainRules.approvalProblem(old, actor.role).orEmpty() }
            if (kind == "complete_intervention") {
                require(operations(actor).none { it.dependsOn == id && it.kind == kind && it.state == "conflict" }) {
                    "Une clôture a déjà été refusée : corrigez-la dans Synchronisation."
                }
                val problem = TerrainRules.completionProblem(old, body.text("solution_report").orEmpty())
                require(problem == null) { problem.orEmpty() }
                // La gamme cochée accompagne la clôture ; les notes existantes sont conservées.
                val checked = old.list("checklist").filter { it.text("done_at") != null }.map {
                    obj("id" to it["id"], "done" to JsonPrimitive(true), "note" to it["note"])
                }
                if (checked.isNotEmpty()) sent = JsonObject(sent + ("checklist" to JsonArray(checked)))
            }
            val at = Instant.now().toString()
            val version = if (id.startsWith("temp_")) null else
                if (old.containsKey("server_updated_at")) old.text("server_updated_at") else old.text("updated_at")
            val (suffix, method) = when (kind) {
                "take_intervention" -> "/take" to "POST"
                "record_time" -> "/technicians/${encode(actor.userId)}/time" to "PUT"
                "complete_intervention" -> "/complete" to "POST"
                "patch_intervention" -> "" to "PATCH"
                else -> error("Action terrain inconnue")
            }
            val operation = Operation(scope = actor.scope, userId = actor.userId, siteId = actor.siteId,
                kind = kind, url = "/api/interventions/${encode(id)}$suffix", method = method,
                body = sent.toString(), occurredAt = at, dependsOn = id, version = version,
                position = dao.nextPosition(actor.scope))
            if (!id.startsWith("temp_") && item(actor, "server_interventions", id) == null)
                save(actor, "server_interventions", old)
            save(actor, "interventions", LocalProjection.apply(old, operation))
            dao.operation(operation)
        }
    }
    /** Coche ou décoche une opération de gamme ; la saisie est durable avant tout envoi. */
    suspend fun check(actor: Actor, id: String, itemId: String, done: Boolean, note: String?) {
        require(actor.can("interventions.edit")) { "Modification non autorisée" }
        val body = obj("done" to JsonPrimitive(done), "note" to note?.trim()?.takeIf { it.isNotEmpty() }?.j())
        require(TerrainRules.inputProblem(body) == null) { TerrainRules.inputProblem(body).orEmpty() }
        transaction {
            val old = requireNotNull(item(actor, "interventions", id)) { "Rechargez l’intervention" }
            require(old.text("status") in setOf("open", "in_progress")) { "Cette intervention est déjà close." }
            require(old.list("checklist").any { it.text("id") == itemId }) { "Rechargez la gamme de l’intervention" }
            val operation = Operation(scope = actor.scope, userId = actor.userId, siteId = actor.siteId,
                kind = "check_item", url = "/api/interventions/${encode(id)}/checklist/${encode(itemId)}",
                method = "PUT", body = body.toString(), dependsOn = id, position = dao.nextPosition(actor.scope))
            if (item(actor, "server_interventions", id) == null) save(actor, "server_interventions", old)
            save(actor, "interventions", LocalProjection.apply(old, operation))
            dao.operation(operation)
        }
    }
    suspend fun sync(actor: Actor): Boolean {
        return QueueRunner.execute(actor, { operations(actor) }, send = { op ->
            val body = wire.parseToJsonElement(op.body).jsonObject.requestBody()
            val path = op.url.removePrefix("/")
            val response = when (op.method) {
                "PATCH" -> api().patch(path, body, op.headers())
                "PUT" -> api().put(path, body, op.headers())
                else -> api().post(path, body, op.headers())
            }
            val reply = response.checked()
            // La route de coche répond par la gamme à jour.
            if (reply is JsonArray) obj("checklist" to reply) else reply.objectOrEmpty()
        }, acknowledge = { op, reply -> transaction { acknowledge(actor, op, reply) } },
            conflict = { op, failure -> resolver.refused(actor, op, failure) })
    }
    private suspend fun acknowledge(actor: Actor, op: Operation, reply: JsonObject) {
        val all = operations(actor)
        QueueProtocol.acknowledge(op, reply, all).filter { it.id != op.id }.forEach { dao.operation(it) }
        val realId = reply.text("id")
        if (op.tempId != null && realId != null) {
            val local = item(actor, "interventions", op.tempId)
            retireItem(actor, "interventions", op.tempId)
            val localFields = if (all.any { it.id != op.id && it.dependsOn == op.tempId })
                local.orEmpty().filterKeys { it !in setOf("id", "code", "site_id", "server_updated_at") }
                else emptyMap()
            save(actor, "interventions", JsonObject(reply + localFields))
            save(actor, "aliases", obj("id" to op.tempId.j(), "real_id" to realId.j()))
        }
        val target = op.dependsOn
        if (op.kind == "check_item" && target != null) {
            val checklist = reply["checklist"] as? JsonArray ?: return done(op)
            val server = item(actor, "server_interventions", target)
            if (server != null) save(actor, "server_interventions", JsonObject(server + ("checklist" to checklist)))
            item(actor, "interventions", target)?.let { local ->
                val remaining = operations(actor).filter { it.id != op.id && it.dependsOn == target && it.kind == "check_item" }
                val merged = LocalProjection.replay(JsonObject(local + ("checklist" to checklist)), remaining)
                save(actor, "interventions", merged)
            }
            done(op)
            return
        }
        val serverId = if (op.kind == "record_time") reply.text("intervention_id") else realId
        if (serverId != null && QueueProtocol.acknowledgedId(op, reply) != null) {
            val previous = item(actor, "server_interventions", serverId)
            var base = if (op.kind == "record_time") previous?.let { LocalProjection.apply(it, op) } else reply
            val checklist = previous?.get("checklist") as? JsonArray
            if (op.kind == "complete_intervention" && base != null && checklist != null && !base.containsKey("checklist")) {
                base = JsonObject(base + ("checklist" to LocalProjection.checks(checklist,
                    wire.parseToJsonElement(op.body).jsonObject.list("checklist"), op.occurredAt)))
            }
            if (base != null) {
                val server = JsonObject(base + mapOf("updated_at" to (reply["updated_at"] ?: JsonNull),
                    "server_updated_at" to (reply["updated_at"] ?: JsonNull)))
                save(actor, "server_interventions", server)
                val remaining = operations(actor).filter { it.id != op.id && it.dependsOn == serverId }
                save(actor, "interventions", LocalProjection.replay(server, remaining))
            }
        }
        // Une ancienne réponse sans condition ne réinitialise pas la version du cache.
        QueueProtocol.acknowledgedId(op, reply)?.let { entityId ->
            item(actor, "interventions", entityId)?.let { old -> save(actor, "interventions",
                JsonObject(old + ("server_updated_at" to reply["updated_at"]!!))) }
        }
        done(op)
    }
    private suspend fun done(op: Operation) =
        dao.operation(op.copy(state = "sent", deletedAt = Instant.now().toString()))
    suspend fun resolve(actor: Actor, id: String, retry: Boolean, reviewedVersion: String? = null) =
        resolver.resolve(actor, id, retry, reviewedVersion)
    suspend fun correct(actor: Actor, id: String, body: JsonObject, minutes: Int?) =
        resolver.correct(actor, id, body, minutes)
    suspend fun get(actor: Actor, path: String): JsonElement? {
        require(actor.siteId.isNotEmpty()); return api().get(path).checked()
    }
    suspend fun consume(actor: Actor, interventionId: String, partId: String, locationId: String, quantity: Int) {
        require(actor.can("stock.movements")) { "Sortie de pièces non autorisée" }
        require(quantity > 0) { "La quantité doit être positive" }
        stockConsumption.consume(actor, interventionId, obj("part_id" to partId.j(),
            "location_id" to locationId.j(), "quantity" to quantity.j()))
    }
}
fun encode(value: String): String = java.net.URLEncoder.encode(value, "UTF-8").replace("+", "%20")
