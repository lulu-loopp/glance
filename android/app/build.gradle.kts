plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "dev.weiyi.glance.remote"
    compileSdk = 35
    // (Its clang links the p2p crate: see below.)
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "dev.weiyi.glance.remote"
        minSdk = 26
        targetSdk = 35
        versionCode = 27
        versionName = "0.5.11"
    }

    // The key the app is published under is its owner's alone: kept outside
    // this repository, said where by GLANCE_APK_KEYSTORE, its password by
    // GLANCE_APK_PASSWORD (the key in it is named "glance"). Without them
    // the release is built unsigned, as anyone can build it.
    val keystore = System.getenv("GLANCE_APK_KEYSTORE")
    val password = System.getenv("GLANCE_APK_PASSWORD")
    val published = if (keystore != null && password != null) {
        signingConfigs.create("published") {
            storeFile = file(keystore)
            storePassword = password
            keyAlias = "glance"
            keyPassword = password
        }
    } else {
        null
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = published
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
        buildConfig = true
    }
}

// The p2p crate as the app calls it (`p2p/android`, see `Across`): built by cargo for each ABI the app is for, the NDK's
// clang its linker, and put with the app's own libraries. Building the app needs Rust with these targets (`rustup target
// add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android`).
val p2pCrate = rootDir.resolve("../p2p")
val p2pLibraries = layout.buildDirectory.dir("p2p")
val p2pBuilds = listOf(
    Triple("arm64-v8a", "aarch64-linux-android", "aarch64-linux-android"),
    Triple("armeabi-v7a", "armv7-linux-androideabi", "armv7a-linux-androideabi"),
    Triple("x86_64", "x86_64-linux-android", "x86_64-linux-android"),
).map { (abi, target, clang) ->
    tasks.register<Exec>("p2p-$abi") {
        val windows = System.getProperty("os.name").startsWith("Windows")
        val host = when {
            windows -> "windows-x86_64"
            System.getProperty("os.name").startsWith("Mac") -> "darwin-x86_64"
            else -> "linux-x86_64"
        }
        val bin = android.ndkDirectory.resolve("toolchains/llvm/prebuilt/$host/bin")
        val linker = bin.resolve("${clang}${android.defaultConfig.minSdk}-clang${if (windows) ".cmd" else ""}")
        val named = target.replace('-', '_')
        val built = (System.getenv("CARGO_TARGET_DIR")?.let(::File) ?: p2pCrate.resolve("android/target")).resolve("$target/release/libglance_p2p.so")
        workingDir = p2pCrate.resolve("android")
        environment("CARGO_TARGET_${named.uppercase()}_LINKER", linker)
        environment("CC_$named", linker)
        environment("AR_$named", bin.resolve("llvm-ar${if (windows) ".exe" else ""}"))
        commandLine("cargo", "build", "--release", "--target", target)
        inputs.dir(p2pCrate.resolve("src"))
        inputs.dir(p2pCrate.resolve("android/src"))
        inputs.files(p2pCrate.resolve("Cargo.toml"), p2pCrate.resolve("android/Cargo.toml"))
        outputs.file(p2pLibraries.map { it.file("$abi/libglance_p2p.so") })
        doLast {
            project.copy {
                from(built)
                into(p2pLibraries.get().dir(abi))
            }
        }
    }
}
android.sourceSets.getByName("main").jniLibs.srcDir(p2pLibraries)
tasks.named("preBuild") { dependsOn(p2pBuilds) }

dependencies {
    implementation(platform("androidx.compose:compose-bom:2024.12.01"))
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.7")
    // The pairing code's QR, read without Google's services (phones sold
    // in mainland China have none).
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")

    // What can be tried on a PC's JVM (the protocol, the pairing link, where what comes is kept): org.json as it is,
    // where the Android library has only its outline.
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
}
