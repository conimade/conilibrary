import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
    id("com.google.devtools.ksp")
}

val releaseSigningProperties = Properties().apply {
    val file = rootProject.file("keystore.properties")
    if (file.isFile) {
        file.inputStream().use { load(it) }
    }
}

fun releaseSigningValue(envName: String, propertyName: String): String? =
    System.getenv(envName)?.takeIf { it.isNotBlank() }
        ?: releaseSigningProperties.getProperty(propertyName)?.takeIf { it.isNotBlank() }

val releaseStoreFile = releaseSigningValue("VPLIB_RELEASE_STORE_FILE", "storeFile")
val releaseStorePassword = releaseSigningValue("VPLIB_RELEASE_STORE_PASSWORD", "storePassword")
val releaseKeyAlias = releaseSigningValue("VPLIB_RELEASE_KEY_ALIAS", "keyAlias")
val releaseKeyPassword = releaseSigningValue("VPLIB_RELEASE_KEY_PASSWORD", "keyPassword")
val releaseSigningConfigured = listOf(
    releaseStoreFile,
    releaseStorePassword,
    releaseKeyAlias,
    releaseKeyPassword,
).all { it != null }

android {
    namespace = "com.vplib"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.vplib"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "1.0.0"

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        ndk {
            abiFilters.add("arm64-v8a")
        }
    }

    signingConfigs {
        if (releaseSigningConfigured) {
            create("release") {
                storeFile = rootProject.file(releaseStoreFile!!)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            if (releaseSigningConfigured) {
                signingConfig = signingConfigs.getByName("release")
            }
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
    }

    testOptions {
        unitTests.isIncludeAndroidResources = true
    }

    sourceSets {
        getByName("main") {
            // T53: package the shared repo assets/models classifier assets into
            // the APK under assets/models/ while keeping app/src/main/assets.
            assets.srcDir(rootProject.file("assets"))
        }
    }

    packaging {
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2024.12.01"))
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.7")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.8.7")
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.compose.material3:material3")
    debugImplementation("androidx.compose.ui:ui-tooling")
    debugImplementation("androidx.compose.ui:ui-test-manifest")

    implementation("androidx.room:room-runtime:2.6.1")
    implementation("androidx.room:room-ktx:2.6.1")
    ksp("androidx.room:room-compiler:2.6.1")
    implementation("org.msgpack:msgpack-core:0.9.8")

    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")

    implementation("net.java.dev.jna:jna:5.13.0@aar")
    testImplementation("net.java.dev.jna:jna:5.13.0")

    testImplementation("junit:junit:4.13.2")
    testImplementation("androidx.test:core:1.6.1")
    testImplementation(platform("androidx.compose:compose-bom:2024.12.01"))
    testImplementation("androidx.compose.ui:ui-test-junit4")
    testImplementation("org.robolectric:robolectric:4.14.1")
}

ksp {
    arg("room.schemaLocation", "$projectDir/schemas")
}

// Build the host cdylib once so JVM unit tests can exercise the generated
// UniFFI Kotlin bindings against the Rust stub implementation.
val hostLibSuffix = when {
    System.getProperty("os.name").startsWith("Windows", ignoreCase = true) -> "dll"
    System.getProperty("os.name").startsWith("Mac", ignoreCase = true) -> "dylib"
    else -> "so"
}
val hostLibDir = rootProject.layout.projectDirectory.dir("rust-core/target/debug")
val hostLibFile = hostLibDir.file("vplib_ffi.$hostLibSuffix").asFile

tasks.register<Exec>("buildHostFfi") {
    group = "verification"
    description = "Builds the host vplib-ffi library for UniFFI JVM unit tests."
    workingDir(rootProject.layout.projectDirectory.dir("rust-core"))
    commandLine("cargo", "build", "-p", "vplib-ffi")
}

tasks.withType<Test>().configureEach {
    dependsOn("buildHostFfi")
    systemProperty("vplib.hostLibrary", hostLibFile.absolutePath)
}

// Keep the gitignored UniFFI Kotlin bindings in sync with the UDL contract.
val uniffiUdlFile = rootProject.layout.projectDirectory
    .file("rust-core/crates/vplib-ffi/src/vplib.udl").asFile
val uniffiKotlinDir = rootProject.layout.projectDirectory
    .dir("app/src/main/java/uniffi/vplib")
val uniffiKotlinFile = uniffiKotlinDir.file("vplib.kt").asFile

val generateUniffiBindings = tasks.register<Exec>("generateUniffiBindings") {
    group = "build"
    description = "Generates Kotlin bindings from rust-core/crates/vplib-ffi/src/vplib.udl."
    workingDir(rootProject.layout.projectDirectory.dir("rust-core"))
    commandLine(
        "cargo", "run", "-p", "vplib-ffi", "--features", "cli", "--bin", "uniffi-bindgen",
        "--", "generate", "crates/vplib-ffi/src/vplib.udl", "--language", "kotlin",
        "--out-dir", "../app/src/main/java", "--no-format",
    )
    onlyIf { !uniffiKotlinFile.exists() || uniffiKotlinFile.lastModified() < uniffiUdlFile.lastModified() }
}

tasks.matching { it.name.startsWith("compile") && it.name.endsWith("Kotlin") }.configureEach {
    dependsOn(generateUniffiBindings)
}

