package fr.apex.maint.data

import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import javax.crypto.spec.SecretKeySpec

/** Parcours complets sur le vrai dépôt : DAO mémoire chiffré et serveur simulé. */
class GmaoParityTest {
    private class Memory : MaintDao {
        val rows = mutableListOf<CacheRow>()
        val queue = mutableListOf<Operation>()
        override suspend fun allCache() = rows.toList()
        override suspend fun allOperations() = queue.toList()
        override suspend fun rows(scope: String, collection: String) = rows.filter {
            it.scope == scope && it.collection == collection && it.deletedAt == null }
        override suspend fun row(scope: String, collection: String, id: String) = rows(scope, collection).find { it.id == id }
        override suspend fun cache(rows: List<CacheRow>) { rows.forEach { row ->
            this.rows.removeAll { it.scope == row.scope && it.collection == row.collection && it.id == row.id }
            this.rows.add(row)
        } }
        override suspend fun operation(op: Operation) { queue.removeAll { it.id == op.id }; queue.add(op) }
        override suspend fun operations(scope: String) = queue.filter { it.scope == scope && it.deletedAt == null }
            .sortedWith(compareBy({ it.position }, { it.id }))
        override fun watchOperations(scope: String) = flowOf(queue.toList())
        override suspend fun nextPosition(scope: String) = (queue.filter { it.scope == scope }.maxOfOrNull { it.position } ?: 0) + 1
        override suspend fun retire(scope: String, collection: String, at: String) {
            rows.replaceAll { if (it.scope == scope && it.collection == collection) it.copy(deletedAt = at) else it }
        }
        override suspend fun purgeCache() { rows.clear() }
        override suspend fun purgeQueue() { queue.clear() }
    }

    private val server = MockWebServer()
    private val raw = Memory()
    private val cipher = PayloadCipher { SecretKeySpec(ByteArray(32) { it.toByte() }, "AES") }
    private val actor = Actor("u", "s", setOf("interventions.view", "interventions.edit"), role = "technicien")
    private lateinit var api: MaintApi

    /** Une nouvelle instance sur le même stockage simule le redémarrage de l'application. */
    private fun repository() = Repository(raw, cipher, StockConsumption({ null }, {}) { api }, { api }, { it() }, { })

    @Before fun start() { server.start(); api = apiAt(server.url("/").toString(), OkHttpClient()) }
    @After fun stop() { server.shutdown() }

    private fun reply(body: String, code: Int = 200) = server.enqueue(MockResponse().setResponseCode(code).setBody(body))
    private fun request(): RecordedRequest = server.takeRequest()
    private fun RecordedRequest.json() = wire.parseToJsonElement(body.readUtf8()).jsonObject

    private fun line(id: String, label: String, required: Boolean, done: String = "null") =
        """{"id":"$id","position":1,"label":"$label","required":$required,"done_at":$done,"note":null}"""
    private val gamme = "[${line("o1", "Consigner", true)},${line("o2", "Nettoyer", false)}]"
    private fun intervention(version: String = "v1", checklist: String? = gamme, status: String = "in_progress",
        extra: String = "") = """{"id":"i","site_id":"s","title":"Pompe","status":"$status","approval":"approved",
        "planned_start":null,"planned_minutes":null,"symptom":null,"cause":null,"remedy":null,"failure_cause_id":null,
        "solution_report":null,"duration_minutes":10,"updated_at":"$version","deleted_at":null$extra
        ${checklist?.let { ",\"checklist\":$it" }.orEmpty()}}"""
    private fun snapshot(intervention: String = intervention(), generated: String = "2026-12-22T10:00:00.000Z",
        full: Boolean = true) = """{"generated_at":"$generated","full":$full,
        "equipments":[{"id":"e","site_id":"s","code":"P1","name":"Pompe","criticality":"critical","production_line_id":"l"}],
        "production_lines":[{"id":"l","site_id":"s","name":"Atelier A","zone_id":"z"},{"id":"l2","site_id":"s","name":"B","zone_id":null}],
        "zones":[{"id":"z","site_id":"s","code":"Z1","name":"Zone Nord","updated_at":"v","deleted_at":null}],
        "failure_causes":[{"id":"f","site_id":"s","code":"F1","name":"Usure","updated_at":"v","deleted_at":null}],
        "interventions":[$intervention],"technicians":[{"intervention_id":"i","user_id":"u","duration_minutes":10}],
        "intervention_ids":["i"]}"""
    private suspend fun loaded(): Repository {
        val repo = repository(); reply(snapshot()); repo.refresh(actor); request(); return repo
    }
    private suspend fun cached(repo: Repository = repository()) = repo.item(actor, "interventions", "i")!!
    private fun done(item: JsonObject, id: String) = item.list("checklist").first { it.text("id") == id }.text("done_at") != null
    private val refusal = """{"error":true,"message":"Conflit : 1 opération(s) obligatoire(s)","code":"completion_incomplete",
        "missing":[{"kind":"operation","id":"o3","label":"Vérifier la pression"}]}"""
    private val report = obj("solution_report" to "Réparé".j())

    @Test fun `un instantane avec ou sans les nouveautes est lisible`() {
        val new = wire.decodeFromString<Snapshot>(snapshot())
        assertEquals(1, new.zones.size); assertEquals(1, new.failure_causes.size)
        assertNull(new.interventions.single().text("symptom"))
        assertEquals("true", new.interventions.single().list("checklist").first().text("required"))
        val old = wire.decodeFromString<Snapshot>("""{"generated_at":"x","full":true,"interventions":[{"id":"i"}]}""")
        assertTrue(old.zones.isEmpty()); assertTrue(old.failure_causes.isEmpty())
        assertTrue(old.interventions.single().list("checklist").isEmpty())
    }

    @Test fun `un cache ancien impose un instantane complet sans perdre la file`() = runBlocking {
        val encrypted = EncryptedDao(raw, cipher)
        encrypted.saveEntity(actor, "meta", obj("id" to "delta".j(), "generated_at" to "2026-12-22T09:00:00Z".j()))
        encrypted.saveEntity(actor, "interventions", obj("id" to "i".j(), "site_id" to "s".j(), "status" to "open".j(), "updated_at" to "v1".j()))
        val waiting = Operation(id = "en-attente", scope = actor.scope, userId = "u", siteId = "s", kind = "patch_intervention",
            url = "/api/interventions/i", method = "PATCH", body = """{"description":"locale"}""", dependsOn = "i", version = "v1", position = 1)
        encrypted.operation(waiting)
        val repo = repository()
        reply(snapshot()); repo.refresh(actor)
        assertEquals("/api/offline/snapshot", request().path)
        assertEquals(waiting, repo.operations(actor).single())
        val item = cached(repo)
        assertEquals("open", item.text("status")); assertEquals(2, item.list("checklist").size)
        assertEquals("Zone Nord", repo.item(actor, "zones", "z")?.text("name"))
        assertEquals("Usure", repo.item(actor, "failure_causes", "f")?.text("name"))
        reply(snapshot(full = false)); repo.refresh(actor)
        assertTrue(request().path!!.startsWith("/api/offline/snapshot?since="))
    }

    @Test fun `une coche hors ligne survit au redemarrage et a un instantane`() = runBlocking {
        loaded().check(actor, "i", "o1", true, null)
        val restarted = repository()
        assertTrue(done(cached(restarted), "o1"))
        assertEquals("v1", cached(restarted).text("updated_at"))
        val op = restarted.operations(actor).single()
        assertNull(op.version); assertEquals("/api/interventions/i/checklist/o1", op.url)
        assertFalse(wire.parseToJsonElement(op.body).jsonObject.containsKey("item_id"))
        // La gamme change sur le serveur pendant que la coche attend encore.
        val changed = "[${line("o1", "Consigner", true)},${line("o3", "Vérifier la pression", true)}]"
        reply(snapshot(intervention("v2", changed))); restarted.refresh(actor)
        assertTrue(done(cached(restarted), "o1")); assertFalse(done(cached(restarted), "o3"))
        assertEquals("v1", cached(restarted).text("updated_at"))
    }

    @Test fun `la coche est envoyee par PUT et la reponse en tableau acquitte`() = runBlocking {
        val repo = loaded()
        repo.check(actor, "i", "o1", true, "  Fait  ")
        reply("[${line("o1", "Consigner", true, "\"2026-12-22T10:05:00Z\"")},${line("o2", "Nettoyer", false)}]")
        assertTrue(repo.sync(actor))
        val sent = request()
        assertEquals("PUT", sent.method); assertEquals("/api/interventions/i/checklist/o1", sent.path)
        assertNull(sent.getHeader("If-Unmodified-Since"))
        assertEquals("""{"done":true,"note":"Fait"}""", sent.body.readUtf8())
        assertTrue(repo.operations(actor).isEmpty())
        assertEquals("2026-12-22T10:05:00Z", cached(repo).list("checklist").first().text("done_at"))
    }

    @Test fun `la liste du site n efface pas la gamme memorisee`() = runBlocking {
        val repo = loaded()
        reply("""{"items":[${intervention(checklist = null)}],"next_cursor":null}""")
        repo.siteInterventions(actor)
        assertEquals(2, cached(repo).list("checklist").size)
    }

    @Test fun `la cloture exige les operations obligatoires et emporte la gamme`() = runBlocking {
        val repo = loaded()
        try { repo.mutate(actor, "i", "complete_intervention", report); fail() }
        catch (e: IllegalArgumentException) { assertTrue(e.message!!.contains("obligatoires")) }
        assertTrue(repo.operations(actor).isEmpty())
        repo.check(actor, "i", "o1", true, "ok")
        repo.mutate(actor, "i", "complete_intervention", obj("solution_report" to "Réparé".j(), "symptom" to "Fuite".j(),
            "failure_cause_id" to "f".j()))
        val body = wire.parseToJsonElement(repo.operations(actor).last().body).jsonObject
        assertEquals(listOf("o1"), body.list("checklist").map { it.text("id") })
        assertEquals("ok", body.list("checklist").single().text("note"))
        val item = cached(repo)
        assertEquals("completed", item.text("status")); assertEquals("Fuite", item.text("symptom"))
        assertEquals(2, item.list("checklist").size); assertEquals("Consigner", item.list("checklist").first().text("label"))
        // La réponse de clôture ne contient pas la gamme : elle reste consultable.
        reply("[${line("o1", "Consigner", true, "\"d\"")},${line("o2", "Nettoyer", false)}]")
        reply(intervention("v2", null, "completed"))
        assertTrue(repo.sync(actor))
        assertTrue(done(cached(repo), "o1")); assertEquals("v2", cached(repo).text("updated_at"))
        assertTrue(repo.operations(actor).isEmpty())
    }

    private suspend fun refusedCompletion(body: String = refusal, code: Int = 409): Repository {
        val repo = loaded()
        repo.check(actor, "i", "o1", true, null)
        reply("[${line("o1", "Consigner", true, "\"d\"")},${line("o2", "Nettoyer", false)}]")
        assertTrue(repo.sync(actor)); request()
        repo.mutate(actor, "i", "complete_intervention", report)
        reply(body, code); assertTrue(repo.sync(actor)); request()
        return repo
    }

    @Test fun `une cloture refusee reste visible avec ses manques et l intervention reste ouverte`() = runBlocking {
        val repo = refusedCompletion()
        val op = repo.operations(actor).single()
        assertEquals("conflict", op.state); assertEquals(409, op.errorStatus)
        assertEquals("Réparé", wire.parseToJsonElement(op.body).jsonObject.text("solution_report"))
        val details = op.conflictDetails()!!
        assertEquals("Conflit : 1 opération(s) obligatoire(s)", details.message)
        assertEquals(listOf(Missing("operation", "o3", "Vérifier la pression")), details.missing)
        assertEquals("in_progress", cached(repo).text("status"))
        // Un instantané avant correction ne referme pas non plus l'intervention.
        reply(snapshot()); repo.refresh(actor)
        assertEquals("in_progress", cached(repo).text("status"))
        try { repo.mutate(actor, "i", "complete_intervention", report); fail() }
        catch (e: IllegalArgumentException) { assertTrue(e.message!!.contains("refusée")) }
        assertEquals(1, repo.operations(actor).size)
        assertEquals("Refus simple", op.copy(error = "Refus simple").conflictDetails()?.message)
    }

    private val changed = "[${line("o1", "Consigner", true, "\"d\"")},${line("o3", "Vérifier la pression", true)}]"
    private fun correction(done: Boolean = true) = obj("solution_report" to "Réparé et vérifié".j(),
        "checklist" to JsonArray(listOf(obj("id" to "o1".j(), "done" to JsonPrimitive(true)),
            obj("id" to "o3".j(), "done" to JsonPrimitive(done)), obj("id" to "disparue".j(), "done" to JsonPrimitive(true)))))

    @Test fun `la correction repart avec de nouvelles cles le temps avant la cloture`() = runBlocking {
        val repo = refusedCompletion()
        val old = repo.operations(actor).single()
        repo.operationAfter(old)
        reply(intervention("v1", changed))
        repo.correct(actor, old.id, correction(), 25)
        request()
        val queue = repo.operations(actor)
        assertEquals(listOf("record_time", "complete_intervention", "patch_intervention"), queue.map { it.kind })
        assertTrue(queue.none { it.id == old.id })
        assertEquals(listOf("v1", "v1"), queue.take(2).map { it.version })
        val body = wire.parseToJsonElement(queue[1].body).jsonObject
        assertEquals(listOf("o1", "o3"), body.list("checklist").map { it.text("id") })
        assertEquals("replaced", raw.queue.first { it.id == old.id }.state)
        assertEquals("completed", cached(repo).text("status"))
        reply("""{"intervention_id":"i","updated_at":"v2"}""")
        reply(intervention("v3", null, "completed"))
        reply(intervention("v4", null, "completed"))
        assertTrue(repo.sync(actor))
        assertEquals("v1", request().getHeader("If-Unmodified-Since"))
        val completion = request()
        assertEquals("v2", completion.getHeader("If-Unmodified-Since"))
        assertEquals(queue[1].id, completion.getHeader("Idempotency-Key"))
        assertNotEquals(old.id, completion.getHeader("Idempotency-Key"))
    }

    /** Ajoute une action bloquée derrière le conflit pour vérifier la conservation de l'ordre. */
    private suspend fun Repository.operationAfter(old: Operation) = EncryptedDao(raw, cipher).operation(Operation(
        scope = actor.scope, userId = "u", siteId = "s", kind = "patch_intervention", url = "/api/interventions/i",
        method = "PATCH", body = """{"description":"ensuite"}""", dependsOn = "i", version = "v1", position = old.position + 1))

    @Test fun `correction incomplete ou intervention close ne modifient rien`() = runBlocking {
        val repo = refusedCompletion()
        val before = repo.operations(actor)
        reply(intervention("v1", changed))
        try { repo.correct(actor, before.single().id, correction(done = false), null); fail() }
        catch (_: IllegalArgumentException) { }
        reply(intervention("v5", changed, "completed"))
        try { repo.correct(actor, before.single().id, correction(), null); fail() }
        catch (e: IllegalArgumentException) { assertTrue(e.message!!.contains("plus ouverte")) }
        assertEquals(before, repo.operations(actor))
    }

    @Test fun `la correction est possible hors ligne avec la derniere version connue`() = runBlocking {
        val repo = refusedCompletion()
        val old = repo.operations(actor).single()
        server.shutdown()
        repo.correct(actor, old.id, correction(), null)
        val fresh = repository().operations(actor).single()
        assertNotEquals(old.id, fresh.id); assertEquals("pending", fresh.state); assertEquals("v1", fresh.version)
        assertEquals(old.position, fresh.position); assertNull(fresh.error)
    }

    @Test fun `les refus 410 413 et 415 ne bloquent pas la file`() = runBlocking {
        for (code in listOf(410, 413, 415)) assertEquals(HttpDisposition.CONFLICT, disposition(code))
        for (code in listOf(408, 429, 500, 503)) assertEquals(HttpDisposition.RETRY, disposition(code))
        val repo = loaded()
        val encrypted = EncryptedDao(raw, cipher)
        for ((index, target) in listOf("a", "b").withIndex()) encrypted.operation(Operation(id = target, scope = actor.scope,
            userId = "u", siteId = "s", kind = "patch_intervention", url = "/api/interventions/$target", method = "PATCH",
            body = "{}", dependsOn = target, position = index + 1L))
        reply("trop grand", 413); reply("""{"id":"b","updated_at":"v2"}""")
        assertTrue(repo.sync(actor))
        assertEquals("a", repo.operations(actor).single().id)
        assertEquals("conflict", repo.operations(actor).single().state)
    }

    @Test fun `le reessai d une coche refusee garde une precondition nulle`() = runBlocking {
        val repo = loaded()
        repo.check(actor, "i", "o1", true, null)
        reply("""{"message":"Intervention déjà close"}""", 409); repo.sync(actor); request()
        val refused = repo.operations(actor).single()
        reply(intervention("v7"))
        repo.resolve(actor, refused.id, true, "v7")
        val retry = repo.operations(actor).single()
        assertNotEquals(refused.id, retry.id); assertNull(retry.version); assertTrue(done(cached(repo), "o1"))
    }

    @Test fun `une demande a valider ne peut pas etre prise par un technicien`() = runBlocking {
        val repo = repository()
        reply(snapshot(intervention(status = "open").replace("\"approval\":\"approved\"", "\"approval\":\"pending\"")))
        repo.refresh(actor)
        try { repo.mutate(actor, "i", "take_intervention", obj()); fail() }
        catch (e: IllegalArgumentException) { assertTrue(e.message!!.contains("validée")) }
        assertTrue(repo.operations(actor).isEmpty())
        repo.mutate(actor.copy(role = "responsable"), "i", "take_intervention", obj())
        assertEquals("approved", cached(repo).text("approval"))
    }

    @Test fun `un diagnostic absent ne remplace rien et les longueurs sont bornees`() {
        val item = obj("status" to "open".j(), "symptom" to "Bruit".j(), "updated_at" to "v1".j())
        val op = Operation(scope = actor.scope, userId = "u", siteId = "s", kind = "complete_intervention", url = "/x",
            method = "POST", body = obj("solution_report" to "ok".j(), "symptom" to JsonNull).toString(), dependsOn = "i")
        assertEquals("Bruit", LocalProjection.apply(item, op).text("symptom"))
        for ((field, limit) in listOf("symptom" to 1024, "cause" to 1024, "remedy" to 2048, "note" to 500)) {
            assertNull(TerrainRules.inputProblem(obj(field to "é".repeat(limit).j())))
            assertNotNull(TerrainRules.inputProblem(obj(field to "é".repeat(limit + 1).j())))
        }
    }
}
