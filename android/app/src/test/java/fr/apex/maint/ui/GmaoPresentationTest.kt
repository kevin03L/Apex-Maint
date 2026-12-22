package fr.apex.maint.ui

import fr.apex.maint.data.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class GmaoPresentationTest {
    private val zones = listOf(obj("id" to "z".j(), "name" to "Zone Nord".j()))
    private val lines = listOf(obj("id" to "l".j(), "name" to "Conditionnement".j(), "zone_id" to "z".j()))

    @Test fun `criticite atelier et zone sont affiches en francais`() {
        val equipment = obj("criticality" to "critical".j(), "production_line_id" to "l".j())
        assertEquals(listOf("Criticité : Critique", "Atelier : Conditionnement", "Zone : Zone Nord"),
            equipmentContext(equipment, lines, zones))
        assertTrue(equipmentContext(obj("production_line_id" to JsonNull), lines, zones).isEmpty())
        assertTrue(equipmentContext(null, lines, zones).isEmpty())
    }

    @Test fun `la famille de cause est retrouvee par son identifiant`() {
        val causes = listOf(obj("id" to "f".j(), "name" to "Usure".j()))
        assertEquals("Usure", failureCauseName(obj("failure_cause_id" to "f".j()), causes))
        assertNull(failureCauseName(obj("failure_cause_id" to JsonNull), causes))
    }

    @Test fun `la correction reprend la saisie et ajoute les operations reclamees`() {
        val server = obj("checklist" to JsonArray(listOf(
            obj("id" to "o1".j(), "label" to "Consigner".j(), "required" to JsonPrimitive(true), "done_at" to JsonNull),
            obj("id" to "o2".j(), "label" to "Nettoyer".j(), "required" to JsonPrimitive(false), "done_at" to "d".j()))))
        val input = obj("checklist" to JsonArray(listOf(obj("id" to "o1".j(), "done" to JsonPrimitive(true)))))
        val rows = correctionChecklist(server, input, listOf(Missing("operation", "o3", "Pression"),
            Missing("field", "duration_minutes", "Temps")))
        assertEquals(listOf("o1", "o2", "o3"), rows.map { it.text("id") })
        assertEquals(listOf(true, true, false), rows.map { it.text("done_at") != null })
        assertEquals("true", rows.last().text("required"))
    }
}
