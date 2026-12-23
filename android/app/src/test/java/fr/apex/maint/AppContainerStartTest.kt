package fr.apex.maint

import android.app.Application
import kotlinx.coroutines.runBlocking
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.After
import fr.apex.maint.data.ApiFailure
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.security.Key
import java.security.KeyStoreSpi
import java.security.Provider
import java.security.SecureRandom
import java.security.Security
import java.security.spec.AlgorithmParameterSpec
import javax.crypto.KeyGeneratorSpi
import javax.crypto.SecretKey
import javax.crypto.spec.SecretKeySpec

/** Démarrage avec une session mémorisée quand le serveur répond mal : la lecture du cache reste ouverte. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class AppContainerStartTest {
    private val server = MockWebServer()
    private var reply = MockResponse()

    @Before fun start() {
        // Le HTTP local n'est accepté qu'en debug.
        assumeTrue(BuildConfig.DEBUG)
        Security.addProvider(FakeAndroidKeyStore())
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest) = reply
        }
        server.start()
    }
    @After fun stop() {
        server.shutdown()
        Security.removeProvider("AndroidKeyStore")
    }

    private fun startsWith(response: MockResponse) = runBlocking {
        reply = response
        val container = AppContainer(RuntimeEnvironment.getApplication())
        container.settings.save("http://localhost:${server.port}/")
        container.secure.put("session", """{"user":{"id":"u","site_id":"s","display_name":"Alex","role":"technicien"},""" +
            """"permissions":["interventions.view"]}""")
        container.initialize()
        assertEquals("u:s", container.actor?.scope)
        assertEquals(1, server.requestCount)
    }

    @Test fun `panne du serveur au demarrage`() = startsWith(MockResponse().setResponseCode(503))
    @Test fun `page de portail captif au demarrage`() =
        startsWith(MockResponse().setHeader("Content-Type", "text/html").setBody("<html>portail</html>"))

    @Test fun `refus du serveur au demarrage`() = runBlocking {
        reply = MockResponse().setResponseCode(403)
        val container = AppContainer(RuntimeEnvironment.getApplication())
        container.settings.save("http://localhost:${server.port}/")
        container.secure.put("session", """{"user":{"id":"u","site_id":"s","display_name":"Alex","role":"technicien"},""" +
            """"permissions":["interventions.view"]}""")
        assertTrue(runCatching { container.initialize() }.exceptionOrNull() is ApiFailure)
        assertNull(container.actor)
    }

    /** Le Keystore Android n'existe pas sur la JVM : clé AES en mémoire sous le même nom de fournisseur. */
    class FakeAndroidKeyStore : Provider("AndroidKeyStore", 1.0, "test") {
        init {
            put("KeyStore.AndroidKeyStore", Store::class.java.name)
            put("KeyGenerator.AES", Generator::class.java.name)
        }
        class Store : KeyStoreSpi() {
            override fun engineGetKey(alias: String?, password: CharArray?): Key? = keys[alias]
            override fun engineLoad(stream: java.io.InputStream?, password: CharArray?) {}
            override fun engineGetCertificateChain(alias: String?) = null
            override fun engineGetCertificate(alias: String?) = null
            override fun engineGetCreationDate(alias: String?) = null
            override fun engineSetKeyEntry(a: String?, k: Key?, p: CharArray?, c: Array<out java.security.cert.Certificate>?) {}
            override fun engineSetKeyEntry(a: String?, k: ByteArray?, c: Array<out java.security.cert.Certificate>?) {}
            override fun engineSetCertificateEntry(a: String?, c: java.security.cert.Certificate?) {}
            override fun engineDeleteEntry(alias: String?) {}
            override fun engineAliases() = java.util.Collections.enumeration(keys.keys)
            override fun engineContainsAlias(alias: String?) = alias in keys
            override fun engineSize() = keys.size
            override fun engineIsKeyEntry(alias: String?) = alias in keys
            override fun engineIsCertificateEntry(alias: String?) = false
            override fun engineGetCertificateAlias(cert: java.security.cert.Certificate?) = null
            override fun engineStore(stream: java.io.OutputStream?, password: CharArray?) {}
        }
        class Generator : KeyGeneratorSpi() {
            override fun engineInit(random: SecureRandom?) {}
            override fun engineInit(params: AlgorithmParameterSpec?, random: SecureRandom?) {}
            override fun engineInit(keysize: Int, random: SecureRandom?) {}
            override fun engineGenerateKey(): SecretKey =
                SecretKeySpec(ByteArray(32) { it.toByte() }, "AES").also { keys["apex_maint_session_v1"] = it }
        }
        companion object { val keys = HashMap<String, SecretKey>() }
    }
}
