plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "dev.vinarky.devsuite.editor"
    compileSdk = 34

    defaultConfig {
        minSdk = 23
    }
}

dependencies {
    implementation(project(":suite-core"))
}
