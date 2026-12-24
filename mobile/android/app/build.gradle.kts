import java.util.Properties

plugins {
    id("com.android.application")
    // The Flutter Gradle Plugin must be applied after the Android and Kotlin Gradle plugins.
    id("dev.flutter.flutter-gradle-plugin")
}

// Release signing: android/key.properties (git-ignored) points at the
// keystore. Without it a release build stops: phones refuse to update from
// one key to another, so a debug-signed release must never get out.
val keyProps = Properties().apply {
    val f = rootProject.file("key.properties")
    if (f.exists()) f.inputStream().use { load(it) }
}

val hasReleaseKey = keyProps.getProperty("storeFile") != null

// Local testing without the release key, only when asked for:
//   ORG_GRADLE_PROJECT_miraDebugSigning=true flutter build apk --release
// (or -PmiraDebugSigning=true with gradlew).
val debugSigning = providers.gradleProperty("miraDebugSigning").orNull == "true"

if (!hasReleaseKey && !debugSigning) {
    gradle.taskGraph.whenReady {
        val release = allTasks.any {
            it.project == project && it.name.contains("Release") &&
                (it.name.startsWith("package") || it.name.startsWith("assemble") || it.name.startsWith("bundle") || it.name.startsWith("install"))
        }
        if (release) {
            throw GradleException(
                "No release signing key: mobile/android/key.properties is missing or has no storeFile " +
                    "(see docs/RELEASING.md, \"Android signing\"). To build a debug-signed APK for your own " +
                    "testing, set ORG_GRADLE_PROJECT_miraDebugSigning=true. Never publish it.",
            )
        }
    }
}

android {
    namespace = "dev.mira.mira"
    compileSdk = flutter.compileSdkVersion
    ndkVersion = flutter.ndkVersion

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    defaultConfig {
        applicationId = "dev.mira.mira"
        // You can update the following values to match your application needs.
        // For more information, see: https://flutter.dev/to/review-gradle-config.
        minSdk = flutter.minSdkVersion
        targetSdk = flutter.targetSdkVersion
        // Uses the version code from pubspec.yaml. When using split APKs, 1000 * ABI_VERSION
        // is added automatically by Flutter. (https://developer.android.com/studio/build/configure-apk-splits#configure-APK-versions)
        // You can force using the value of versionCode by specifying the `-P force-version-code-ignoring-abi=true`
        // flag during build.
        versionCode = flutter.versionCode
        versionName = flutter.versionName
    }

    signingConfigs {
        if (hasReleaseKey) {
            create("release") {
                storeFile = file(keyProps.getProperty("storeFile"))
                storePassword = keyProps.getProperty("storePassword")
                keyAlias = keyProps.getProperty("keyAlias")
                keyPassword = keyProps.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        release {
            // The debug key only gets here with miraDebugSigning (see above).
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
        // Profile builds (performance tracing) install over the release app.
        maybeCreate("profile").apply {
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

flutter {
    source = "../.."
}
