# Keep Kotlinx Serialization models
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.AnnotationsKt
-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep,includedescriptorclasses class com.chorus.mobile.core.**$$serializer { *; }
-keepclassmembers class com.chorus.mobile.core.** {
    *** Companion;
}
-keepclasseswithmembers class com.chorus.mobile.core.** {
    kotlinx.serialization.KSerializer serializer(...);
}
