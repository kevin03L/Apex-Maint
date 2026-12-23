package fr.apex.maint.data

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import androidx.exifinterface.media.ExifInterface
import androidx.core.content.FileProvider
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext

class Documents(private val context: Context,
    // Injectable pour les tests JVM, qui n'ont ni manifeste ni ressources.
    private val share: (File) -> Uri = { FileProvider.getUriForFile(context, "${context.packageName}.files", it) },
    private val api: () -> MaintApi) {
    private val temporary = TemporaryFiles(context.cacheDir)
    fun claimPhoto(uri: Uri): Uri = Uri.fromFile(temporary.claimPhoto(requireNotNull(uri.lastPathSegment)))
    fun deletePhoto(uri: Uri) { context.contentResolver.delete(uri, null, null) }
    suspend fun upload(actor: Actor, interventionId: String, uri: Uri, photo: Boolean) {
        require(actor.can("documents.create")) { "Ajout de documents non autorisé" }
        require(!interventionId.startsWith("temp_")) { "Synchronisez d’abord l’intervention" }
        val maximum = requireNotNull(api().get("api/documents/limits").checked().objectOrEmpty().text("max_size_mb")?.toLongOrNull()) {
            "Limite d’envoi indisponible"
        }
        val limit = maximum * 1024 * 1024
        // Une photo brute peut dépasser la limite avant sa réduction.
        val rawLimit = if (photo) maxOf(limit, 30L * 1024 * 1024) else limit
        val resolver = context.contentResolver
        val name = if (photo) "photo.jpg" else documentFile { resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        } } ?: "document"
        val safeName = if (photo) "photo.jpg" else name.substringAfterLast('/').substringAfterLast('\\')
            .filter { it >= ' ' && it != '"' }.take(180).ifBlank { "document" }
        val file = documentFile { temporary.create(external = false) }
        try {
            documentFile {
                (resolver.openInputStream(uri) ?: throw java.io.FileNotFoundException()).use { input -> file.outputStream().use { output ->
                    val buffer = ByteArray(8192); var size = 0L
                    while (true) {
                        val count = input.read(buffer); if (count < 0) break
                        size += count
                        require(size <= rawLimit) { "Le fichier dépasse la limite de $maximum Mio" }
                        output.write(buffer, 0, count)
                    }
                } }
                if (photo) File(requireNotNull(uri.path)).delete()
                if (photo) {
                    val orientation = runCatching { ExifInterface(file.path).getAttributeInt(
                        ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL) }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)
                    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                    BitmapFactory.decodeFile(file.path, bounds)
                    var sample = 1
                    while (maxOf(bounds.outWidth, bounds.outHeight) / sample > 1600) sample *= 2
                    val bitmap = requireNotNull(BitmapFactory.decodeFile(file.path,
                        BitmapFactory.Options().apply { inSampleSize = sample })) { "Photo illisible" }
                    val rotation = when (orientation) {
                        ExifInterface.ORIENTATION_ROTATE_90, ExifInterface.ORIENTATION_TRANSPOSE -> 90f
                        ExifInterface.ORIENTATION_ROTATE_180, ExifInterface.ORIENTATION_FLIP_VERTICAL -> 180f
                        ExifInterface.ORIENTATION_ROTATE_270, ExifInterface.ORIENTATION_TRANSVERSE -> 270f
                        else -> 0f
                    }
                    val matrix = Matrix().apply {
                        postRotate(rotation)
                        if (orientation in setOf(ExifInterface.ORIENTATION_FLIP_HORIZONTAL, ExifInterface.ORIENTATION_FLIP_VERTICAL,
                                ExifInterface.ORIENTATION_TRANSPOSE, ExifInterface.ORIENTATION_TRANSVERSE)) postScale(-1f, 1f)
                    }
                    val upright = Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, matrix, true)
                    try { file.outputStream().use { upright.compress(Bitmap.CompressFormat.JPEG, 80, it) } }
                    finally { if (upright !== bitmap) upright.recycle(); bitmap.recycle() }
                }
                require(file.length() <= limit) { "Le document dépasse la limite de $maximum Mio" }
            }
            val mime = if (photo) "image/jpeg" else documentFile { resolver.getType(uri) } ?: "application/octet-stream"
            val multipart = DocumentUpload.body(file, interventionId, safeName, mime, photo)
            api().post("api/documents", multipart).checked()
        } catch (e: Exception) {
            debugFailure("envoi documentaire", e)
            throw e
        } finally {
            file.delete()
            if (photo) File(requireNotNull(uri.path)).delete()
        }
    }
    suspend fun download(actor: Actor, documentId: String, extension: String): File {
        require(actor.can("documents.view")) { "Lecture non autorisée" }
        val suffix = extension.filter { it.isLetterOrDigit() }.take(10).ifBlank { "bin" }
        val file = temporary.createDownload(suffix)
        var complete = false
        try {
            requireNotNull(api().download("api/documents/${encode(documentId)}/download?download=1").checked()).use { body ->
                body.byteStream().use { input -> file.outputStream().use { output ->
                    val buffer = ByteArray(8192)
                    while (true) {
                        currentCoroutineContext().ensureActive()
                        val count = input.read(buffer); if (count < 0) break
                        output.write(buffer, 0, count)
                    }
                } }
            }
            complete = true
            return file
        } finally { if (!complete) file.delete() }
    }
    /**
     * Ouvre le document obtenu dès que l'application est à l'écran : en arrière-plan, Android ignore
     * l'ouverture sans le signaler. Un échec ou une annulation ne laisse aucune copie en attente.
     */
    suspend fun openWhenVisible(mime: String, visible: StateFlow<Boolean>, fetch: suspend () -> File) {
        var file: File? = null
        try {
            val ready = fetch().also { file = it }
            visible.first { it }
            withContext(Dispatchers.Main.immediate) { open(ready, mime) }
        } finally { file?.delete() }
    }
    private fun open(download: File, mime: String) {
        // Déconnexion ou changement de site pendant l'attente : la copie a été effacée.
        check(download.isFile) { "Document indisponible : relancez le téléchargement" }
        val file = temporary.publish(download)
        val uri = share(file)
        val intent = Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        try { context.startActivity(intent) }
        catch (e: Exception) { file.delete(); throw e }
    }
}
