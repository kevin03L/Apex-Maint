package fr.apex.maint.data

import android.app.Application
import android.content.ContentValues
import android.database.sqlite.SQLiteDatabase
import androidx.room.Room
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import javax.crypto.spec.SecretKeySpec

/**
 * Mise à niveau avec des saisies en attente : une vraie base SQLite au schéma de la version
 * précédente est remplie dans son format, puis ouverte par Room et le dépôt actuels.
 * Le Keystore n'existant pas sur la JVM, seule la clé AES est remplacée par une clé de test.
 * L'application réelle (et donc AppContainer) n'est pas démarrée.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class UpgradeTest {
    private val context get() = RuntimeEnvironment.getApplication()
    private val cipher = PayloadCipher { SecretKeySpec(ByteArray(32) { it.toByte() }, "AES") }
    private val actor = Actor("u", "s", setOf("interventions.view", "interventions.edit",
        "interventions.create", "stock.movements"), role = "technicien")
    private val server = MockWebServer()
    private val backend = Backend()
    private lateinit var api: MaintApi
    private var database: MaintDatabase? = null
    private var stockStore: String? = null

    @Before fun start() {
        server.dispatcher = backend; server.start()
        api = apiAt(server.url("/").toString(), OkHttpClient())
    }
    @After fun stop() {
        database?.close(); server.shutdown(); context.deleteDatabase(NAME)
    }

    /** Ouvre comme AppContainer ; une seconde ouverture simule le redémarrage de l'application. */
    private fun open(): Repository {
        database?.close()
        val db = Room.databaseBuilder(context, MaintDatabase::class.java, NAME).build()
        database = db
        return Repository(db, cipher, StockConsumption({ stockStore }, { stockStore = it }) { api }) { api }
    }
    private val raw get() = requireNotNull(database).dao()

    // --- Base de la version précédente --------------------------------------------------------

    private val report = "Réparé : joint Ø 40 remplacé, 12 € de pièces.\nContrôle « OK » — $MARK"

    private fun operation(position: Long, kind: String, target: String, body: String, version: String? = null,
        id: String = "cle-$position", state: String = "pending", error: String? = null, status: Int? = null,
        deletedAt: String? = null): Operation {
        val (suffix, method) = when (kind) {
            "take_intervention" -> "/take" to "POST"
            "record_time" -> "/technicians/u/time" to "PUT"
            "complete_intervention" -> "/complete" to "POST"
            else -> "" to "PATCH"
        }
        val creation = kind == "create_intervention"
        return Operation(id = id, scope = "u:s", userId = "u", siteId = "s", kind = kind,
            url = if (creation) "/api/interventions" else "/api/interventions/$target$suffix",
            method = if (creation) "POST" else method, body = body,
            occurredAt = "2026-11-30T08:${position.toString().padStart(2, '0')}:00.123Z",
            dependsOn = if (creation) null else target, tempId = if (creation) target else null,
            version = version, state = state, error = error, errorStatus = status, deletedAt = deletedAt,
            position = position)
    }
    private fun creation(title: String, type: String, extra: String = "") =
        """{"title":"$title","description":"Fuite à l’arrière $MARK","type":"$type","priority":"high",""" +
            """"machine_state":"DEGRADE","equipment_id":"e"$extra,"site_id":"s",""" +
            """"reported_at":"2026-11-30T08:00:00Z","technician_ids":["u"]}"""
    private fun text(value: String) = JsonPrimitive(value).toString()
    private val take = """{"technician_ids":["u"]}"""
    private fun time(minutes: Int) = """{"duration_minutes":$minutes}"""
    private fun patch(value: String) = """{"description":${text(value)},"solution_report":${text(report)}}"""
    private val complete get() = """{"solution_report":${text(report)}}"""

    /** Les dix saisies qui doivent partir, dans cet ordre. */
    private val sendable get() = listOf(
        operation(1, "create_intervention", "temp_a", creation("Pompe à vis", "corrective")),
        operation(2, "take_intervention", "temp_a", take),
        operation(3, "record_time", "temp_a", time(0)),
        operation(4, "take_intervention", "i1", take, "v1"),
        operation(5, "patch_intervention", "temp_a", patch("Précision ajoutée\nhors ligne")),
        operation(6, "record_time", "i1", time(35), "v1"),
        operation(7, "complete_intervention", "temp_a", complete),
        operation(8, "patch_intervention", "i1", patch("é è ê ë à â ç ù û ô î œ æ € ° « » —"), "v1"),
        operation(9, "complete_intervention", "i1", complete, "v1"),
        operation(13, "create_intervention", "temp_b", creation("Déjà réparé", "a_posteriori",
            ""","solution_report":"Fait","duration_minutes":20,"started_at":"2026-11-30T07:40:00Z","completed_at":"2026-11-30T08:00:00Z"""")),
    )
    /** Refus enregistrés en texte simple par l'ancienne version, et saisie bloquée derrière l'un d'eux. */
    private val held get() = listOf(
        operation(10, "patch_intervention", "i2", patch("Modification refusée"), "v1", state = "conflict",
            error = "L’intervention a été modifiée sur le serveur", status = 412),
        operation(11, "record_time", "i2", time(5), "v1"),
        operation(12, "complete_intervention", "i3", complete, "v1", state = "conflict",
            error = "État incompatible avec cette action", status = 409),
    )
    private val history get() = listOf(
        operation(14, "take_intervention", "i1", take, "v0", id = "envoyee", state = "sent", deletedAt = "d"),
        operation(15, "record_time", "i1", time(1), "v0", id = "abandonnee", state = "abandoned", deletedAt = "d"),
        operation(16, "patch_intervention", "i1", "{}", "v0", id = "remplacee", state = "replaced",
            error = "Ancien refus", status = 412, deletedAt = "d"),
    )

    private fun cached(id: String, status: String, extra: String = "", updated: String = "v1") =
        """{"id":"$id","site_id":"s","code":"BT-$id","title":"Intervention $id $MARK","status":"$status",""" +
            """"updated_at":"$updated","server_updated_at":"v1","technicians":[{"user_id":"u","duration_minutes":10}]$extra}"""

    private val cache get() = listOf(
        Triple("interventions", "i1", cached("i1", "completed")),
        Triple("server_interventions", "i1", cached("i1", "open")),
        Triple("interventions", "i2", cached("i2", "in_progress")),
        Triple("server_interventions", "i2", cached("i2", "in_progress")),
        // L'ancienne version laissait à l'écran « clôturée » une clôture refusée.
        Triple("interventions", "i3", cached("i3", "completed", ""","solution_report":"x"""", "2026-11-30T08:12:00Z")),
        Triple("server_interventions", "i3", cached("i3", "in_progress")),
        Triple("interventions", "i9", cached("i9", "open")),
        Triple("interventions", "temp_a", cached("temp_a", "completed", ""","solution_report":${text(report)}""")),
        Triple("interventions", "temp_b", cached("temp_b", "completed")),
        Triple("equipments", "e", """{"id":"e","site_id":"s","code":"P1","name":"Pompe $MARK"}"""),
        Triple("meta", "delta", """{"id":"delta","generated_at":"2026-11-30T07:00:00Z"}"""),
        Triple("aliases", "temp_z", """{"id":"temp_z","real_id":"i1"}"""),
    )

    /** Schéma figé de la version précédente (dernier commit) : ne pas le faire suivre les entités. */
    private fun seed(encrypted: Boolean) {
        context.deleteDatabase(NAME)
        val file = context.getDatabasePath(NAME).also { it.parentFile!!.mkdirs() }
        val db = SQLiteDatabase.openOrCreateDatabase(file, null)
        db.execSQL("CREATE TABLE snapshot (`scope` TEXT NOT NULL, `collection` TEXT NOT NULL, `id` TEXT NOT NULL, `payload` TEXT NOT NULL, `deletedAt` TEXT, PRIMARY KEY(`scope`, `collection`, `id`))")
        db.execSQL("CREATE TABLE operations (`id` TEXT NOT NULL, `scope` TEXT NOT NULL, `userId` TEXT NOT NULL, `siteId` TEXT NOT NULL, `kind` TEXT NOT NULL, `url` TEXT NOT NULL, `method` TEXT NOT NULL, `body` TEXT NOT NULL, `occurredAt` TEXT NOT NULL, `dependsOn` TEXT, `tempId` TEXT, `version` TEXT, `state` TEXT NOT NULL, `error` TEXT, `errorStatus` INTEGER, `deletedAt` TEXT, `position` INTEGER NOT NULL, PRIMARY KEY(`id`))")
        db.execSQL("CREATE TABLE room_master_table (id INTEGER PRIMARY KEY,identity_hash TEXT)")
        db.execSQL("INSERT INTO room_master_table VALUES(42, '$IDENTITY')")
        fun seal(context: String, value: String) = if (encrypted) cipher.encrypt(context, value) else value
        cache.forEach { (collection, id, payload) ->
            db.insertOrThrow("snapshot", null, ContentValues().apply {
                put("scope", "u:s"); put("collection", collection); put("id", id)
                put("payload", seal("cache:u:s:$collection:$id", payload))
            })
        }
        (sendable + held + history).forEach { op ->
            db.insertOrThrow("operations", null, ContentValues().apply {
                put("id", op.id); put("scope", op.scope); put("userId", op.userId); put("siteId", op.siteId)
                put("kind", op.kind); put("url", op.url); put("method", op.method)
                put("body", seal("operation:u:s:${op.id}", op.body))
                put("occurredAt", op.occurredAt); put("dependsOn", op.dependsOn); put("tempId", op.tempId)
                put("version", op.version); put("state", op.state)
                put("error", op.error?.let { seal("operation:u:s:${op.id}:error", it) })
                put("errorStatus", op.errorStatus); put("deletedAt", op.deletedAt); put("position", op.position)
            })
        }
        db.version = 1
        db.close()
    }

    // --- Serveur simulé : contrôle If-Unmodified-Since comme le vrai ---------------------------

    private data class Sent(val method: String, val path: String, val key: String, val occurred: String?,
        val since: String?, val body: String)

    private class Backend : Dispatcher() {
        val writes = mutableListOf<Sent>()
        val reads = mutableListOf<String>()
        val versions = mutableMapOf("i1" to "v1", "i2" to "w9", "i3" to "v1")
        /** Nombre d'écritures acceptées avant une panne unique. */
        var failAfter = -1
        private var counter = 0

        private fun intervention(id: String) = """{"id":"$id","site_id":"s","title":"Serveur $id","updated_at":"${versions[id]}",""" +
            """"status":"${if (id == "i1") "open" else "in_progress"}","deleted_at":null}"""
        private fun json(body: String, code: Int = 200) = MockResponse().setResponseCode(code).setBody(body)

        @Synchronized override fun dispatch(request: RecordedRequest): MockResponse {
            val path = request.path!!
            if (request.method == "GET") {
                reads.add(path)
                if (path.startsWith("/api/offline/snapshot")) return json(
                    """{"generated_at":"2026-12-22T10:00:00Z","full":true,"intervention_ids":["i1","i2","i3"],""" +
                        """"equipments":[{"id":"e","site_id":"s","code":"P1","name":"Pompe à jour"}],""" +
                        """"interventions":[${intervention("i1")},${intervention("i2")},${intervention("i3")}],""" +
                        """"technicians":[{"intervention_id":"i1","user_id":"u","duration_minutes":10}]}""")
                return json(intervention(path.substringAfterLast('/')))
            }
            if (writes.size == failAfter) { failAfter = -1; return json("{}", 503) }
            val body = request.body.readUtf8()
            val since = request.getHeader("If-Unmodified-Since")
            writes.add(Sent(request.method!!, path, request.getHeader("Idempotency-Key")!!,
                request.getHeader("X-Occurred-At"), since, body))
            if (path.endsWith("/parts")) return json("{}")
            val id = if (path == "/api/interventions") {
                if (body.contains("Déjà réparé")) "srv-b" else "srv-a"
            } else path.split('/')[3]
            if (since != null && since != versions[id]) return json("""{"message":"Modifiée sur le serveur"}""", 412)
            versions[id] = "n${++counter}"
            if (path.endsWith("/time")) return json(
                """{"intervention_id":"$id","user_id":"u","duration_minutes":1,"updated_at":"${versions[id]}"}""")
            val status = if (path.endsWith("/complete") || id == "srv-b") "completed" else "in_progress"
            return json("""{"id":"$id","site_id":"s","title":"Serveur $id","status":"$status","updated_at":"${versions[id]}"}""")
        }
    }

    /** Ordre, clés, dates d'action, préconditions et corps des dix envois hérités. */
    private fun assertSentInOrder(writes: List<Sent>) {
        val expected = sendable
        assertEquals(expected.map { it.id }, writes.map { it.key })
        assertEquals(expected.map { it.method }, writes.map { it.method })
        assertEquals(expected.map { it.occurredAt }, writes.map { it.occurred })
        assertEquals(expected.map { it.url.replace("temp_a", "srv-a") }, writes.map { it.path })
        assertEquals(expected.map { wire.parseToJsonElement(it.body) }, writes.map { wire.parseToJsonElement(it.body) })
        // Chaque précondition suit la version renvoyée par l'écriture précédente de la même intervention.
        assertEquals(listOf(null, "n1", "n2", "v1", "n3", "n4", "n5", "n6", "n8", null), writes.map { it.since })
    }

    private suspend fun status(repo: Repository, id: String) = repo.item(actor, "interventions", id)?.text("status")

    private suspend fun assertNothingLost(repo: Repository) {
        assertEquals((sendable + held).sortedBy { it.position }, repo.operations(actor))
    }

    private fun databaseBytes(): String {
        val file = context.getDatabasePath(NAME)
        return listOf(file, file.resolveSibling("$NAME-wal")).filter { it.exists() }
            .joinToString("") { String(it.readBytes(), Charsets.ISO_8859_1) }
    }

    @Test fun `base chiffree de la version precedente intacte puis resynchronisee dans l ordre`() = runBlocking {
        seed(encrypted = true)
        var repo = open()
        repo.protectCache()
        val db = requireNotNull(database).openHelper.readableDatabase
        assertEquals(1, db.version)
        db.query("SELECT identity_hash FROM room_master_table").use { it.moveToFirst(); assertEquals(IDENTITY, it.getString(0)) }
        assertNothingLost(repo)
        cache.filterNot { it.first == "interventions" && it.second == "i3" }.forEach { (collection, id, payload) ->
            assertEquals(wire.parseToJsonElement(payload), repo.item(actor, collection, id))
        }
        // Sans aucun échange réseau, la clôture anciennement refusée n'est plus affichée comme faite.
        assertEquals("in_progress", status(repo, "i3"))
        assertTrue(backend.reads.isEmpty())
        // La reprise est sans effet au redémarrage suivant.
        repo = open()
        repo.protectCache()
        assertEquals("in_progress", status(repo, "i3"))
        val before = raw.allOperations().associateBy { it.id }

        repo.refresh(actor)
        // Cache d'ancien format : instantané complet demandé, sans « since ».
        assertEquals(listOf("/api/offline/snapshot"), backend.reads)
        assertNothingLost(repo)
        assertEquals(before, raw.allOperations().associateBy { it.id })
        assertNull("l'instantané complet retire l'entrée sans saisie", repo.item(actor, "interventions", "i9"))
        assertEquals("Pompe à jour", repo.item(actor, "equipments", "e")?.text("name"))
        assertEquals("completed", status(repo, "temp_a"))
        assertEquals("completed", status(repo, "temp_b"))
        assertEquals("completed", status(repo, "i1"))
        assertEquals("in_progress", status(repo, "i2"))
        assertEquals("la clôture refusée n'est plus affichée comme faite", "in_progress", status(repo, "i3"))

        assertTrue(repo.sync(actor))
        assertSentInOrder(backend.writes)
        assertEquals(held, repo.operations(actor))
        assertNull(repo.item(actor, "interventions", "temp_a"))
        assertEquals("srv-a", repo.item(actor, "aliases", "temp_a")?.text("real_id"))
        assertEquals("completed", status(repo, "srv-a"))
        assertEquals("completed", status(repo, "srv-b"))
        assertEquals("completed", status(repo, "i1"))
        // L'historique n'est ni renvoyé ni réécrit.
        val after = raw.allOperations().associateBy { it.id }
        history.forEach { assertEquals(before[it.id], after[it.id]) }

        // Un nouveau redémarrage ne renvoie rien.
        assertTrue(open().also { it.protectCache() }.sync(actor))
        assertEquals(sendable.size, backend.writes.size)
    }

    @Test fun `ancienne base non chiffree convertie puis reprise apres une panne et un redemarrage`() = runBlocking {
        seed(encrypted = false)
        assertTrue(databaseBytes().contains(MARK))
        var repo = open()
        repo.protectCache()
        assertNothingLost(repo)
        assertTrue(raw.allCache().all { it.payload.startsWith("gcm1:") })
        assertTrue(raw.allOperations().all { it.body.startsWith("gcm1:") && it.error?.startsWith("gcm1:") != false })
        assertFalse("aucun contenu en clair ne reste dans les fichiers SQLite", databaseBytes().contains(MARK))

        // Ordre de l'application : envoi de la file, puis instantané.
        backend.failAfter = 4
        assertFalse(repo.sync(actor))
        assertEquals(sendable.size - 4 + held.size, repo.operations(actor).size)
        repo = open()
        repo.protectCache()
        assertTrue(repo.sync(actor))
        assertSentInOrder(backend.writes)
        repo.refresh(actor)
        assertEquals(held, repo.operations(actor))
        assertEquals("in_progress", status(repo, "i3"))
    }

    @Test fun `les refus en texte simple restent lisibles et se resolvent avec une nouvelle cle`() = runBlocking {
        seed(encrypted = true)
        val repo = open()
        repo.protectCache()
        assertTrue(repo.sync(actor))
        backend.writes.clear()

        val (conflict, blocked, closure) = repo.operations(actor)
        assertEquals("L’intervention a été modifiée sur le serveur", conflict.conflictDetails()?.message)
        assertEquals("État incompatible avec cette action", closure.conflictDetails()?.message)
        assertTrue(closure.conflictDetails()!!.missing.isEmpty())

        repo.resolve(actor, conflict.id, retry = true, reviewedVersion = "w9")
        repo.correct(actor, closure.id, obj("solution_report" to "Corrigé".j()), 15)
        assertTrue(repo.sync(actor))

        val (retried, stale, timed, completed) = backend.writes
        assertNotEquals(conflict.id, retried.key)
        assertEquals("w9", retried.since)
        assertEquals(wire.parseToJsonElement(conflict.body), wire.parseToJsonElement(retried.body))
        // La saisie bloquée garde sa clé et sa précondition d'origine : elle demande sa propre résolution.
        assertEquals(blocked.id to "v1", stale.key to stale.since)
        assertEquals("/api/interventions/i3/technicians/u/time", timed.path)
        assertEquals("v1", timed.since)
        assertEquals("/api/interventions/i3/complete", completed.path)
        assertNotEquals(closure.id, completed.key)
        // La clôture corrigée suit la version issue du temps envoyé juste avant.
        assertTrue(completed.since!!.startsWith("n"))
        val remaining = repo.operations(actor).single()
        assertEquals(listOf(blocked.id, "conflict", blocked.body),
            listOf(remaining.id, remaining.state, remaining.body))
        assertEquals("completed", status(repo, "i3"))
    }

    @Test fun `une sortie de piece en attente avant mise a jour garde sa cle`() = runBlocking {
        seed(encrypted = true)
        // Format de SecureStore « stock_attempts » de la version précédente (chiffrement Keystore non couvert).
        val identity = """{"scope":"u:s","route":"api/interventions/i1/parts","body":{"part_id":"p","location_id":"l","quantity":2}}"""
        stockStore = JsonObject(mapOf(identity to JsonPrimitive("cle-stock"))).toString()
        val repo = open()
        repo.protectCache()
        repo.consume(actor, "i1", "p", "l", 2)
        assertEquals("cle-stock", backend.writes.single().key)
        assertEquals("{}", stockStore)
        assertNothingLost(repo)
    }

    private companion object {
        const val NAME = "terrain.db"
        const val IDENTITY = "f51298508e7c45ca344681498adc3248"
        const val MARK = "MARQUEUR-CONFIDENTIEL"
    }
}
