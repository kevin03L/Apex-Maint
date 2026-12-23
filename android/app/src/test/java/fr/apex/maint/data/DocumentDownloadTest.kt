package fr.apex.maint.data

import android.app.Activity
import android.app.Application
import android.net.Uri
import fr.apex.maint.ui.downloadAuthority
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okhttp3.mockwebserver.SocketPolicy
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.io.File
import java.io.IOException

/** Quitter l'application pendant un téléchargement ne doit ni effacer ni tronquer le document. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class DocumentDownloadTest {
    private val context get() = RuntimeEnvironment.getApplication()
    private val actor = Actor("u", "s", setOf("documents.view"))
    private val content = "contenu complet du document"
    private fun copies() = listOf("external", "document_work")
        .flatMap { File(context.cacheDir, it).listFiles()?.toList().orEmpty() }

    private fun withServer(work: suspend CoroutineScope.(MockWebServer, Documents) -> Unit) = runBlocking {
        MockWebServer().use { server ->
            // Adresse unique : avec « localhost » (IPv4 et IPv6 sous Linux), une coupure ferait essayer l'autre.
            server.start(java.net.InetAddress.getByName("127.0.0.1"), 0)
            val api = apiAt("http://127.0.0.1:${server.port}/", OkHttpClient.Builder().retryOnConnectionFailure(false).build())
            work(server, Documents(context, { Uri.parse("content://test/${it.name}") }) { api })
        }
    }

    @Test fun `depart et retour pendant le telechargement conservent le document`() = withServer { server, documents ->
        val lifecycle = TemporaryFiles(context.cacheDir)
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                lifecycle.paused()
                return MockResponse().setBody(content)
            }
        }
        val file = documents.download(actor, "d", "pdf")
        lifecycle.resumed()
        assertEquals(content, file.readText())
    }

    @Test fun `louverture attend le retour au premier plan`() = withServer { server, documents ->
        server.enqueue(MockResponse().setBody(content))
        val visible = MutableStateFlow(false)
        val lifecycle = TemporaryFiles(context.cacheDir)
        var downloaded: File? = null
        val job = launch(start = CoroutineStart.UNDISPATCHED) {
            documents.openWhenVisible("application/pdf", visible) {
                documents.download(actor, "d", "pdf").also { downloaded = it; lifecycle.paused() }
            }
        }
        while (downloaded == null) kotlinx.coroutines.delay(10)
        yield()
        assertNull(shadowOf(context).nextStartedActivity)
        lifecycle.resumed(); visible.value = true
        job.join()
        assertNotNull(shadowOf(context).nextStartedActivity)
        val shared = copies().single()
        assertEquals("external", shared.parentFile?.name)
        assertEquals(content, shared.readText())
    }

    @Test fun `annulation pendant lattente ne laisse aucune copie`() = withServer { server, documents ->
        server.enqueue(MockResponse().setBody(content))
        var downloaded = false
        val job = launch {
            documents.openWhenVisible("application/pdf", MutableStateFlow(false)) {
                documents.download(actor, "d", "pdf").also { downloaded = true }
            }
        }
        while (!downloaded) kotlinx.coroutines.delay(10)
        job.cancelAndJoin()
        assertEquals(emptyList<File>(), copies())
    }

    @Test fun `transfert coupe nettoie le fichier partiel et la relance reussit`() = withServer { server, documents ->
        server.enqueue(MockResponse().setBody("x".repeat(100_000))
            .setSocketPolicy(SocketPolicy.DISCONNECT_DURING_RESPONSE_BODY))
        try { documents.download(actor, "d", "pdf"); fail() } catch (_: IOException) { }
        assertEquals(emptyList<File>(), copies())
        server.enqueue(MockResponse().setBody(content))
        assertEquals(content, documents.download(actor, "d", "pdf").readText())
    }

    @Test fun `le demarrage efface les telechargements orphelins`() {
        val files = TemporaryFiles(context.cacheDir)
        val partial = files.createDownload("pdf")
        val claimed = files.create(external = false)
        files.purgeDownloads()
        assertFalse(partial.exists()); assertTrue(claimed.exists())
    }

    @Test fun `autorite sans navigateur affiche un message sans plantage`() {
        val activity = Robolectric.buildActivity(Activity::class.java).get()
        shadowOf(context).checkActivities(true)
        val messages = mutableListOf<String>()
        downloadAuthority(activity, "https://gmao.exemple/", { messages.add(it) })
        assertTrue(messages.single().startsWith("Aucun navigateur disponible"))
    }
}
