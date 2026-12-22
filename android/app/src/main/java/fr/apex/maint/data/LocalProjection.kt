package fr.apex.maint.data

import kotlinx.serialization.json.*

/** Projection d’affichage uniquement ; elle ne recale jamais les préconditions de la file. */
object LocalProjection {
    fun apply(item: JsonObject, operation: Operation): JsonObject {
        val body = wire.parseToJsonElement(operation.body).jsonObject
        val fields = item.toMutableMap()
        // Une coche ne change pas la version de l'intervention sur le serveur, ni donc ici.
        if (operation.kind == "check_item") {
            val itemId = java.net.URLDecoder.decode(operation.url.substringAfterLast('/'), "UTF-8")
            (item["checklist"] as? JsonArray)?.let {
                fields["checklist"] = checks(it, listOf(JsonObject(body + ("id" to itemId.j()))), operation.occurredAt)
            }
            return JsonObject(fields)
        }
        fields["server_updated_at"] = if (item.containsKey("server_updated_at"))
            item["server_updated_at"] ?: JsonNull else item["updated_at"] ?: JsonNull
        fields["updated_at"] = operation.occurredAt.j()
        when (operation.kind) {
            "take_intervention" -> {
                fields["status"] = "in_progress".j()
                if (item.text("approval") == "pending") fields["approval"] = "approved".j()
                if (item.text("started_at") == null) fields["started_at"] = operation.occurredAt.j()
                val techs = item.list("technicians")
                if (techs.none { it.text("user_id") == operation.userId }) fields["technicians"] =
                    JsonArray(techs + obj("user_id" to operation.userId.j(), "duration_minutes" to JsonNull))
            }
            "record_time" -> {
                val minutes = requireNotNull(body.text("duration_minutes")?.toIntOrNull()) { "Temps invalide" }
                require(minutes >= 0) { "Le temps doit être positif" }
                val techs = item.list("technicians").toMutableList()
                val previous = techs.find { it.text("user_id") == operation.userId }
                val previousTime = previous?.text("duration_minutes")?.toIntOrNull() ?: 0
                techs.removeAll { it.text("user_id") == operation.userId }
                techs.add(JsonObject((previous ?: obj("user_id" to operation.userId.j())) +
                    ("duration_minutes" to minutes.j())))
                fields["technicians"] = JsonArray(techs)
                fields["duration_minutes"] = ((item.text("duration_minutes")?.toIntOrNull() ?: 0) - previousTime + minutes).j()
            }
            "complete_intervention" -> {
                require(!body.text("solution_report").isNullOrBlank()) { "Le compte rendu est obligatoire" }
                fields["status"] = "completed".j(); fields["completed_at"] = operation.occurredAt.j()
                if (item.text("approval") == "pending") fields["approval"] = "approved".j()
                (item["checklist"] as? JsonArray)?.let {
                    fields["checklist"] = checks(it, body.list("checklist"), operation.occurredAt)
                }
                // Comme le serveur, un diagnostic absent conserve la valeur existante.
                fields.putAll(body.filter { it.key !in setOf("checklist", "final_equipment_status") && it.value != JsonNull })
            }
            "patch_intervention" -> fields.putAll(body)
        }
        return JsonObject(fields)
    }

    /** Applique des entrées `{id, done, note?}` ; la date d'une coche déjà posée est conservée. */
    fun checks(checklist: JsonArray, entries: List<JsonObject>, at: String): JsonArray {
        val wanted = entries.associateBy { it.text("id") }
        return JsonArray(checklist.map { element ->
            val current = element as? JsonObject ?: return@map element
            val entry = wanted[current.text("id")] ?: return@map current
            val done = entry.text("done") == "true"
            JsonObject(current + mapOf(
                "done_at" to (if (done) current.text("done_at")?.j() ?: at.j() else JsonNull),
                "note" to (entry.text("note")?.trim()?.takeIf { it.isNotEmpty() }?.j() ?: JsonNull)))
        })
    }

    /** Une clôture refusée n'est plus projetée : l'intervention ne doit pas paraître close. */
    fun replay(server: JsonObject, operations: List<Operation>): JsonObject =
        operations.filter { it.deletedAt == null && !(it.state == "conflict" && it.kind == "complete_intervention") }
            .fold(server) { current, op -> apply(current, op) }

    /**
     * Intègre un nouvel état serveur sous des opérations non acquittées. Tant qu'une opération attend,
     * seuls la gamme (coches en attente comprises) et les champs inconnus du cache sont repris.
     */
    fun refreshed(local: JsonObject?, server: JsonObject, operations: List<Operation>): JsonObject {
        val replayed = replay(server, operations)
        if (local == null || operations.all { it.state == "conflict" }) return replayed
        return JsonObject(replayed.filterKeys { it !in local } + local + replayed.filterKeys { it == "checklist" })
    }
}
