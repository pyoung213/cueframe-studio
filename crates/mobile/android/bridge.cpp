#include <jni.h>
#include <cstring>
#include <climits>
#include "../cueframe.h"

extern "C" JNIEXPORT jbyteArray JNICALL
Java_studio_cueframe_Editor_edit(JNIEnv* env, jclass, jbyteArray request) {
    if (!request) return nullptr;
    const auto length = env->GetArrayLength(request);
    auto bytes = env->GetByteArrayElements(request, nullptr);
    if (!bytes) return nullptr;
    auto reply = cueframe_edit(reinterpret_cast<uint8_t*>(bytes), length);
    env->ReleaseByteArrayElements(request, bytes, JNI_ABORT);
    if (!reply) return nullptr;
    const auto size = std::strlen(reply);
    auto output = size <= INT_MAX ? env->NewByteArray(static_cast<jsize>(size)) : nullptr;
    if (output) env->SetByteArrayRegion(output, 0, static_cast<jsize>(size), reinterpret_cast<jbyte*>(reply));
    cueframe_free(reply);
    return output;
}
