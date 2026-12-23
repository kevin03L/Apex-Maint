import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
    alias(libs.plugins.ksp)
}
android {
    namespace = "fr.apex.maint"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    defaultConfig {
        applicationId = "fr.apex.maint"
        minSdk = 26
        targetSdk = 36
        versionCode = 3
        versionName = "0.9.1"
    }
    // Signature release : fichier hors dépôt (chemin par défaut ou APEX_MAINT_KEYSTORE_PROPERTIES).
    // Sans ce fichier, la variante release est produite non signée.
    val signature = file(
        System.getenv("APEX_MAINT_KEYSTORE_PROPERTIES")
            ?: "${System.getProperty("user.home")}/.apex-maint/signature/keystore.properties"
    )
    if (signature.isFile) {
        val props = Properties()
        signature.inputStream().use { stream -> props.load(stream) }
        signingConfigs {
            create("release") {
                storeFile = file(props.getProperty("storeFile"))
                storePassword = props.getProperty("storePassword")
                keyAlias = props.getProperty("keyAlias")
                keyPassword = props.getProperty("keyPassword")
            }
        }
        buildTypes.getByName("release").signingConfig = signingConfigs.getByName("release")
    }
    buildTypes.getByName("release") {
        isMinifyEnabled = true
        isShrinkResources = true
        proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
    }
    buildFeatures { compose = true; buildConfig = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    // Avis de version uniquement informatifs : les versions sont figées et montées volontairement.
    lint { disable += setOf("GradleDependency", "NewerVersionAvailable", "AndroidGradlePluginVersion") }
    // Robolectric ne charge pas SQLite depuis un dépôt Maven dont le chemin contient une espace
    // (profil Windows « Prénom Nom ») : ses artefacts vont alors dans un dossier sans espace.
    testOptions.unitTests.all { test ->
        if (' ' in System.getProperty("user.home")) {
            listOf(gradle.gradleUserHomeDir, rootDir.resolve(".gradle"))
                .firstOrNull { ' ' !in it.path }
                ?.let { test.systemProperty("maven.repo.local", it.resolve("robolectric-m2").path) }
        }
    }
}
kotlin { compilerOptions { jvmTarget.set(JvmTarget.JVM_17) } }
ksp { arg("room.schemaLocation", "$projectDir/schemas") }
dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.preview)
    debugImplementation(libs.compose.tooling)
    implementation(libs.compose.material3)
    implementation(libs.compose.icons)
    implementation(libs.compose.adaptive)
    implementation(libs.activity)
    implementation(libs.core)
    implementation(libs.exifinterface)
    implementation(libs.navigation)
    implementation(libs.lifecycle.compose)
    implementation(libs.lifecycle.viewmodel)
    implementation(libs.room.runtime)
    implementation(libs.room.ktx)
    ksp(libs.room.compiler)
    implementation(libs.work)
    implementation(libs.okhttp)
    implementation(libs.retrofit)
    implementation(libs.retrofit.serialization)
    implementation(libs.serialization)
    implementation(libs.coroutines)
    implementation(libs.camera.core)
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.view)
    implementation(libs.barcode)
    implementation(libs.datastore)
    testImplementation(libs.junit)
    testImplementation(libs.mockwebserver)
    // Vraie base SQLite et Room sur la JVM (test de mise à niveau).
    testImplementation(libs.robolectric)
}
