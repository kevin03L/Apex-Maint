package fr.apex.maint.data

import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.UUID

/** Copies privées en clair, jamais sauvegardées. Horloge injectable pour la purge. */
class TemporaryFiles(private val cache: File, private val now: () -> Long = System::currentTimeMillis) {
    private val shared = File(cache, "external")
    private val work = File(cache, "document_work")
    private var departed = shared.listFiles()?.toList().orEmpty()
    private companion object { const val CAPTURE = "capture-"; const val PARTIAL = "partiel-" }
    fun create(extension: String = "bin", external: Boolean = true): File {
        val folder = (if (external) shared else work).apply { check(mkdirs() || isDirectory) }
        val suffix = extension.filter { it.isLetterOrDigit() }.take(10).ifBlank { "bin" }
        return File(folder, "${UUID.randomUUID()}.$suffix").apply { check(createNewFile()); setLastModified(now()) }
    }
    /** Le résultat de l'appareil photo arrive après la reprise d'une activité recréée : la capture doit y survivre. */
    fun createCapture(): File = create("jpg").let { file ->
        File(file.parentFile, CAPTURE + file.name).also { check(file.renameTo(it)) }
    }
    /** Un téléchargement s'écrit hors du dossier partagé : la reprise de l'activité ne peut pas l'effacer. */
    fun createDownload(extension: String): File = create(extension, external = false).let { file ->
        File(file.parentFile, PARTIAL + file.name).also { check(file.renameTo(it)) }
    }
    /** Partage un téléchargement complet, au dernier moment avant son ouverture. */
    fun publish(file: File): File {
        val target = File(shared.apply { check(mkdirs() || isDirectory) }, file.name.removePrefix(PARTIAL))
        Files.move(file.toPath(), target.toPath(), StandardCopyOption.ATOMIC_MOVE)
        target.setLastModified(now())
        return target
    }
    /** Au démarrage du processus, aucun téléchargement n'est en cours : les restes sont orphelins. */
    fun purgeDownloads() { work.listFiles()?.filter { it.name.startsWith(PARTIAL) }?.forEach { it.delete() } }
    fun purgeExpired(maxAgeMillis: Long = 5 * 60_000L) {
        listOf(shared, work, File(cache, "documents"), File(cache, "photos")).forEach { folder ->
            folder.listFiles()?.filter { it.isFile && now() - it.lastModified() >= maxAgeMillis }
                ?.forEach { it.delete() }
        }
    }
    fun claimPhoto(name: String): File {
        require(name == File(name).name) { "Nom de capture invalide" }
        val source = File(shared, name)
        val target = create("jpg", external = false)
        try { Files.move(source.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING); return target }
        catch (e: Exception) { target.delete(); source.delete(); throw e }
    }
    fun paused() { departed = shared.listFiles()?.toList().orEmpty() }
    // Une capture créée par le retour de permission appartient au prochain départ, pas au précédent.
    // Une capture en cours est déplacée ou supprimée par son résultat, à défaut par la purge du démarrage.
    fun resumed() {
        departed.filter { it.isFile && !it.name.startsWith(CAPTURE) }.forEach { it.delete() }
        departed = emptyList()
    }
    fun clear() {
        listOf(shared, work, File(cache, "documents"), File(cache, "photos")).forEach { folder ->
            folder.listFiles()?.filter { it.isFile }?.forEach { it.delete() }
        }
        departed = emptyList()
    }
}
