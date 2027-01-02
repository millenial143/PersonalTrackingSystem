#include <jni.h>
#include <stdlib.h>
#include <lame.h>

JNIEXPORT jint JNICALL
Java_dev_pts_toolchainsmoke_NativeProbe_value(JNIEnv *env, jobject instance) {
    (void)env;
    (void)instance;
    return 42;
}

JNIEXPORT jbyteArray JNICALL
Java_dev_pts_toolchainsmoke_NativeProbe_encodeMp3(JNIEnv *env, jobject instance, jshortArray input, jint rate) {
    (void)instance;
    const jsize samples = (*env)->GetArrayLength(env, input);
    if (samples <= 0 || samples > 16000 * 600 || rate != 16000) {
        (*env)->ThrowNew(env, (*env)->FindClass(env, "java/lang/IllegalArgumentException"), "Smoke encoder expects mono 16 kHz PCM");
        return NULL;
    }
    lame_t encoder = lame_init();
    const int capacity = samples * 5 / 4 + 7200;
    unsigned char *output = malloc((size_t)capacity);
    jshort *pcm = (*env)->GetShortArrayElements(env, input, NULL);
    int total = -1;
    if (encoder && output && pcm) {
        lame_set_num_channels(encoder, 1);
        lame_set_in_samplerate(encoder, rate);
        lame_set_out_samplerate(encoder, rate);
        lame_set_mode(encoder, MONO);
        lame_set_brate(encoder, 64);
        lame_set_quality(encoder, 5);
        lame_set_bWriteVbrTag(encoder, 0);
        if (lame_init_params(encoder) == 0) {
            int written = lame_encode_buffer(encoder, pcm, pcm, samples, output, capacity);
            if (written >= 0) {
                int flushed = lame_encode_flush(encoder, output + written, capacity - written);
                if (flushed >= 0) total = written + flushed;
            }
        }
    }
    if (pcm) (*env)->ReleaseShortArrayElements(env, input, pcm, JNI_ABORT);
    if (encoder) lame_close(encoder);
    jbyteArray result = NULL;
    if (total > 0) {
        result = (*env)->NewByteArray(env, total);
        if (result) (*env)->SetByteArrayRegion(env, result, 0, total, (jbyte *)output);
    }
    free(output);
    if (!result && !(*env)->ExceptionCheck(env)) {
        (*env)->ThrowNew(env, (*env)->FindClass(env, "java/lang/IllegalStateException"), "LAME encoding failed");
    }
    return result;
}
