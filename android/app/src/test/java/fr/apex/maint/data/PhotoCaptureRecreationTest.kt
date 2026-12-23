package fr.apex.maint.data

import android.app.Activity
import android.app.Application
import android.content.ComponentName
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.LaunchedEffect
import androidx.core.net.toUri
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/**
 * L'appareil photo tourne l'écran : Android recrée l'activité, qui reprend avant que Compose
 * n'ait réenregistré le lanceur et livré le résultat. La capture ne doit pas être effacée entre-temps.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class PhotoCaptureRecreationTest {
    class Camera : ComponentActivity() {
        override fun onPause() { files.paused(); super.onPause() }
        override fun onResume() { super.onResume(); events.add("reprise"); files.resumed() }
        override fun onCreate(savedInstanceState: Bundle?) {
            super.onCreate(savedInstanceState)
            setContent {
                val photo = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { success ->
                    events.add("resultat")
                    if (success) claimed = runCatching { files.claimPhoto(requireNotNull(capture)).readText() }.getOrNull()
                }
                LaunchedEffect(Unit) {
                    if (savedInstanceState == null) photo.launch("content://test/capture".toUri())
                }
            }
        }
    }

    @Test fun `la capture survit a la recreation de lactivite`() {
        val context = RuntimeEnvironment.getApplication()
        shadowOf(context.packageManager).addActivityIfNotPresent(ComponentName(context, Camera::class.java))
        files = TemporaryFiles(context.cacheDir); events.clear(); claimed = null
        val file = files.createCapture()
        capture = file.name

        val controller = Robolectric.buildActivity(Camera::class.java).setup()
        shadowOf(android.os.Looper.getMainLooper()).idle()
        val request = requireNotNull(shadowOf(controller.get() as Activity).nextStartedActivityForResult)
        val state = Bundle()
        controller.pause().saveInstanceState(state).stop().destroy()
        file.writeText("photo")
        events.clear()

        val recreated = Robolectric.buildActivity(Camera::class.java).create(state).start().restoreInstanceState(state)
        shadowOf(recreated.get() as Activity).receiveResult(request.intent, Activity.RESULT_OK, Intent())
        recreated.postCreate(state).resume().visible()
        shadowOf(android.os.Looper.getMainLooper()).idle()

        assertEquals(listOf("reprise", "resultat"), events)
        assertEquals("photo", claimed)
    }

    companion object {
        lateinit var files: TemporaryFiles
        var capture: String? = null
        var claimed: String? = null
        val events = mutableListOf<String>()
    }
}
