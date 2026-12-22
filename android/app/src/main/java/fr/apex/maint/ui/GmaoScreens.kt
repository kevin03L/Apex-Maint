package fr.apex.maint.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import fr.apex.maint.data.*
import fr.apex.maint.ui.theme.*
import kotlinx.serialization.json.*

/** Gamme à cocher ; les opérations obligatoires sont signalées en toutes lettres. */
@Composable internal fun Checklist(items: List<JsonObject>, enabled: Boolean,
    toggle: (String, Boolean) -> Unit, note: ((String, Boolean, String) -> Unit)? = null) {
    items.forEach { item ->
        val id = item.text("id") ?: return@forEach
        val done = item.text("done_at") != null
        Row(Modifier.fillMaxWidth().heightIn(min = ApexLayout.touch)
            .toggleable(done, enabled = enabled, role = Role.Checkbox, onValueChange = { toggle(id, it) }),
            verticalAlignment = Alignment.CenterVertically) {
            Checkbox(done, null, enabled = enabled)
            Spacer(Modifier.width(ApexLayout.gap))
            Column(Modifier.weight(1f)) {
                Text(item.text("label").orEmpty())
                Text(if (item.text("required") == "true") "Obligatoire" else "Facultative",
                    color = LocalApexTokens.current.muted, style = MaterialTheme.typography.bodyMedium)
            }
        }
        val existing = item.text("note").orEmpty()
        if (note != null && enabled) {
            var open by remember(id) { mutableStateOf(false) }
            var text by remember(id, existing) { mutableStateOf(existing) }
            if (existing.isNotBlank() && !open) Text("Note : $existing", style = MaterialTheme.typography.bodyMedium)
            ApexTextButton({ open = !open }) { Text(if (open) "Fermer la note" else "Note de l’opération") }
            if (open) {
                Field("Note", text, { text = it }, lines = 2, limit = 500)
                Action("Enregistrer la note", text.codePointCount(0, text.length) <= 500) { note(id, done, text); open = false }
            }
        } else if (existing.isNotBlank()) Text("Note : $existing", style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable internal fun DiagnosisFields(causes: List<JsonObject>, symptom: String, changeSymptom: (String) -> Unit,
    cause: String, changeCause: (String) -> Unit, remedy: String, changeRemedy: (String) -> Unit,
    family: String, changeFamily: (String) -> Unit) {
    Field("Symptôme", symptom, changeSymptom, lines = 2, limit = 1024)
    Field("Cause", cause, changeCause, lines = 2, limit = 1024)
    Field("Remède", remedy, changeRemedy, lines = 2, limit = 2048)
    Picker("Famille de cause", family, listOf("" to "Non renseignée") + causes.map {
        it.text("id").orEmpty() to it.text("name").orEmpty()
    }, changeFamily)
}

internal fun failureCauseName(item: JsonObject, causes: List<JsonObject>): String? =
    item.text("failure_cause_id")?.let { id ->
        causes.find { it.text("id") == id }?.text("name") ?: item.text("failure_cause_label") ?: "Famille non chargée"
    }

/** Criticité, atelier et zone de l'équipement, depuis le cache. */
internal fun equipmentContext(equipment: JsonObject?, lines: List<JsonObject>, zones: List<JsonObject>): List<String> {
    if (equipment == null) return emptyList()
    val line = equipment.text("production_line_id")?.let { id -> lines.find { it.text("id") == id } }
    val zone = line?.text("zone_id")?.let { id -> zones.find { it.text("id") == id } }
    return listOfNotNull(
        equipment.text("criticality")?.let { "Criticité : ${criticalityLabel(it)}" },
        line?.text("name")?.let { "Atelier : $it" },
        zone?.text("name")?.let { "Zone : $it" })
}

internal fun criticalityLabel(value: String) = when (value) {
    "low" -> "Faible"; "medium" -> "Moyenne"; "high" -> "Élevée"; "critical" -> "Critique"; else -> value
}

/**
 * Lignes proposées à la correction : la dernière gamme connue, complétée des opérations réclamées par le serveur,
 * avec les coches de la saisie refusée.
 */
internal fun correctionChecklist(server: JsonObject?, input: JsonObject, missing: List<Missing>): List<JsonObject> {
    val known = server?.list("checklist").orEmpty()
    val ids = known.mapNotNull { it.text("id") }.toSet()
    val required = missing.filter { it.kind == "operation" }.associateBy { it.id }
    val rows = known + required.values.filter { it.id !in ids }.map {
        obj("id" to it.id.j(), "label" to it.label.j(), "required" to JsonPrimitive(true))
    }
    val typed = input.list("checklist").associateBy { it.text("id") }
    return rows.map { row ->
        val id = row.text("id")
        val entry = typed[id]
        val done = if (entry != null) entry.text("done") == "true" && id !in required
            else row.text("done_at") != null && id !in required
        JsonObject(row + mapOf("done_at" to if (done) "saisie".j() else JsonNull,
            "note" to (entry?.get("note") ?: row["note"] ?: JsonNull),
            "required" to JsonPrimitive(row.text("required") == "true" || id in required)))
    }
}

/** Rouvre une clôture refusée, préremplie avec la saisie, pour la compléter et la renvoyer. */
@Composable internal fun FixCompletionDialog(vm: MaintViewModel, s: UiState, op: Operation, server: JsonObject?,
    close: () -> Unit) {
    val input = remember(op.id) { wire.parseToJsonElement(op.body).jsonObject }
    val details = op.conflictDetails()
    val missing = details?.missing.orEmpty()
    var report by rememberDraft(vm, "${op.id}:fix-report", input.text("solution_report").orEmpty())
    var symptom by rememberDraft(vm, "${op.id}:fix-symptom", input.text("symptom") ?: server?.text("symptom").orEmpty())
    var cause by rememberDraft(vm, "${op.id}:fix-cause", input.text("cause") ?: server?.text("cause").orEmpty())
    var remedy by rememberDraft(vm, "${op.id}:fix-remedy", input.text("remedy") ?: server?.text("remedy").orEmpty())
    var family by rememberDraft(vm, "${op.id}:fix-family",
        input.text("failure_cause_id") ?: server?.text("failure_cause_id").orEmpty())
    var minutes by rememberDraft(vm, "${op.id}:fix-minutes", "")
    // Les coches de la correction sont chiffrées comme les autres brouillons.
    var ticks by rememberDraft(vm, "${op.id}:fix-ticks", "")
    val overrides = if (ticks.isEmpty()) JsonObject(emptyMap()) else wire.parseToJsonElement(ticks).jsonObject
    val rows = correctionChecklist(server, input, missing).map { row ->
        overrides[row.text("id")]?.let {
            JsonObject(row + ("done_at" to if ((it as JsonPrimitive).booleanOrNull == true) "saisie".j() else JsonNull))
        } ?: row
    }
    val needsTime = missing.any { it.id == "duration_minutes" }
    val pending = rows.count { it.text("required") == "true" && it.text("done_at") == null }
    val time = minutes.trim().toIntOrNull()
    val valid = report.isNotBlank() && pending == 0 && (minutes.isBlank() || (time != null && time >= 0)) &&
        (!needsTime || time != null)
    AlertDialog(onDismissRequest = close, title = { Text("Corriger la clôture") },
        text = { Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(ApexLayout.itemGap)) {
            details?.let { Text(it.message, color = MaterialTheme.colorScheme.error) }
            missing.forEach { Text("Manquant : ${it.label}", color = MaterialTheme.colorScheme.error) }
            Field("Travaux réalisés", report, { report = it }, lines = 3, limit = 16384)
            Field(if (needsTime) "Mon temps total en minutes (obligatoire)" else "Mon temps total en minutes (facultatif)",
                minutes, { minutes = it }, number = true)
            if (rows.isNotEmpty()) Text("Gamme", style = MaterialTheme.typography.titleSmall)
            Checklist(rows, !s.busy, { id, done ->
                ticks = JsonObject(overrides + (id to JsonPrimitive(done))).toString()
            })
            if (pending > 0) Text("$pending opération(s) obligatoire(s) à cocher.", color = LocalApexTokens.current.muted)
            DiagnosisFields(s.failureCauses, symptom, { symptom = it }, cause, { cause = it },
                remedy, { remedy = it }, family, { family = it })
        } },
        confirmButton = { ApexTextButton({
            val body = obj("solution_report" to report.j(),
                "symptom" to symptom.takeIf { it.isNotBlank() }?.j(), "cause" to cause.takeIf { it.isNotBlank() }?.j(),
                "remedy" to remedy.takeIf { it.isNotBlank() }?.j(), "failure_cause_id" to family.takeIf { it.isNotBlank() }?.j(),
                "checklist" to JsonArray(rows.mapNotNull { row ->
                    val done = row.text("done_at") != null
                    val wasDone = server?.list("checklist")?.any { it.text("id") == row.text("id") && it.text("done_at") != null } == true
                    if (!done && !wasDone) null
                    else obj("id" to row["id"], "done" to JsonPrimitive(done), "note" to row["note"])
                }))
            vm.correct(op, JsonObject(body.filterValues { it != JsonNull }), time, close)
        }, enabled = valid && !s.busy) { Text("Renvoyer la clôture") } },
        dismissButton = { ApexTextButton(close) { Text("Annuler") } })
}
