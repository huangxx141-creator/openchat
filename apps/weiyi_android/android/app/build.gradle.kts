import java.security.KeyStore
import java.security.cert.X509Certificate
import javax.naming.ldap.LdapName

plugins {
    id("com.android.application")
    // AGP 9+ 内置 Kotlin 支持，Flutter Gradle Plugin 必须在 Android 插件之后应用
    id("dev.flutter.flutter-gradle-plugin")
}

val releaseStore = providers.environmentVariable("WEIYI_RELEASE_STORE_FILE").orNull
val releaseStorePassword = providers.environmentVariable("WEIYI_RELEASE_STORE_PASSWORD").orNull
val releaseAlias = providers.environmentVariable("WEIYI_RELEASE_KEY_ALIAS").orNull
val releaseKeyPassword = providers.environmentVariable("WEIYI_RELEASE_KEY_PASSWORD").orNull
val hasReleaseSigning = listOf(releaseStore, releaseStorePassword, releaseAlias, releaseKeyPassword)
    .all { !it.isNullOrBlank() }

val verifyReleaseSigning = tasks.register("verifyWeiYiReleaseSigning") {
    doLast {
        check(hasReleaseSigning && file(requireNotNull(releaseStore)).isFile) {
            "Release signing is not configured. Build debug for internal acceptance."
        }
        check(!releaseAlias.equals("androiddebugkey", ignoreCase = true)) {
            "A debug signing identity is not a release key"
        }
        val password = requireNotNull(releaseStorePassword).toCharArray()
        try {
            val keys = KeyStore.getInstance(file(requireNotNull(releaseStore)), password)
            val cert = keys.getCertificate(requireNotNull(releaseAlias)) as? X509Certificate
            check(keys.isKeyEntry(releaseAlias) && cert != null) { "Missing release signing identity" }
            check(LdapName(cert.subjectX500Principal.name).rdns.none {
                it.type.equals("CN", ignoreCase = true) && it.value.toString().equals("Android Debug", ignoreCase = true)
            }) { "Refusing an Android Debug certificate for a release build" }
        } finally {
            password.fill('\u0000')
        }
    }
}
tasks.matching { it.name == "preReleaseBuild" }.configureEach { dependsOn(verifyReleaseSigning) }

android {
    namespace = "im.weiyi.android"
    compileSdk = 36
    ndkVersion = "26.3.11579264"

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    defaultConfig {
        applicationId = "im.weiyi.android"
        minSdk = 26
        targetSdk = 34
        versionCode = flutter.versionCode
        versionName = flutter.versionName

        // 支持主流真机架构（arm64-v8a / armeabi-v7a）与模拟器架构（x86_64），与 cargo-ndk 产物一致
        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
        }
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("weiyiRelease") {
                storeFile = file(requireNotNull(releaseStore))
                storePassword = releaseStorePassword
                keyAlias = releaseAlias
                keyPassword = releaseKeyPassword
            }
        }
    }
    buildTypes {
        getByName("debug") {
            applicationIdSuffix = ".preview"
            versionNameSuffix = "-test"
            isMinifyEnabled = false
            isShrinkResources = false
        }
        getByName("release") {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            signingConfig = signingConfigs.findByName("weiyiRelease")
        }
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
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

dependencies {
    implementation("androidx.core:core-ktx:1.13.1")
    implementation("androidx.fragment:fragment-ktx:1.8.2")
    implementation("androidx.biometric:biometric:1.1.0")
}
