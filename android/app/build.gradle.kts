plugins { id("com.android.application"); id("org.jetbrains.kotlin.android") }
val cargo = rootDir.resolve("../Cargo.toml").readText()
val appVersion = Regex("(?m)^version = \"(.+)\"").find(cargo)!!.groupValues[1]
fun env(name: String, fallback: String) = "\"" + (System.getenv(name)?.ifBlank { null } ?: fallback) + "\""
android {
    namespace = "com.aethryonlabs.tervia"
    compileSdk = 35
    defaultConfig {
        applicationId = "com.aethryonlabs.terviaconnect"
        minSdk = 26; targetSdk = 35
        versionCode = appVersion.split(".").fold(0) { a, p -> a * 1000 + p.toInt() }
        versionName = appVersion
        buildConfigField("String", "CLOUD", env("TERVIA_CLOUD", ""))
        buildConfigField("String", "REPO", env("GITHUB_REPOSITORY", "YOUR_GITHUB_USERNAME/tervia-connect"))
    }
    buildFeatures { buildConfig = true }
    val store = System.getenv("ANDROID_KEYSTORE")?.ifBlank { null }
    if (store != null) signingConfigs.create("release") {
        storeFile = file(store); storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
        keyAlias = "tervia"; keyPassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
    }
    buildTypes { release { isMinifyEnabled = true; isShrinkResources = true; signingConfig = signingConfigs.getByName(if (store != null) "release" else "debug"); proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt")) } }
    compileOptions { sourceCompatibility = JavaVersion.VERSION_17; targetCompatibility = JavaVersion.VERSION_17 }
    kotlinOptions { jvmTarget = "17" }
}
