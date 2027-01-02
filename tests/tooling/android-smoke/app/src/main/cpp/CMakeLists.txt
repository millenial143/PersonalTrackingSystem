cmake_minimum_required(VERSION 3.22.1)
project(pts_toolchain_probe LANGUAGES C)
if(NOT EXISTS "${LAME_SOURCE_DIR}/include/lame.h")
    message(FATAL_ERROR "Run scripts/prepare-android.sh dependency-install to prepare pinned LAME sources")
endif()

# Let the upstream configure script detect the actual NDK ABI; keep all its
# generated files in the CMake build directory and never modify source archives.
set(LAME_CONFIG_DIR "${CMAKE_CURRENT_BINARY_DIR}/lame-config")
file(MAKE_DIRECTORY "${LAME_CONFIG_DIR}")
if(ANDROID_ABI STREQUAL "arm64-v8a")
    set(LAME_HOST aarch64-linux-android)
elseif(ANDROID_ABI STREQUAL "x86_64")
    set(LAME_HOST x86_64-linux-android)
else()
    message(FATAL_ERROR "This smoke fixture supports arm64-v8a and x86_64 only")
endif()
if(NOT EXISTS "${LAME_CONFIG_DIR}/config.h")
    execute_process(
        COMMAND "${CMAKE_COMMAND}" -E env
            "CC=${CMAKE_C_COMPILER} --target=${CMAKE_C_COMPILER_TARGET} --sysroot=${CMAKE_SYSROOT}"
            "AR=${CMAKE_AR}" "RANLIB=${CMAKE_RANLIB}" "CFLAGS=-fPIC"
            sh "${LAME_SOURCE_DIR}/configure" "--host=${LAME_HOST}"
            --disable-frontend --disable-decoder --disable-shared --enable-static
        WORKING_DIRECTORY "${LAME_CONFIG_DIR}"
        RESULT_VARIABLE LAME_CONFIG_RESULT
        OUTPUT_FILE "${LAME_CONFIG_DIR}/configure-output.log"
        ERROR_FILE "${LAME_CONFIG_DIR}/configure-error.log"
    )
    if(NOT LAME_CONFIG_RESULT EQUAL 0)
        message(FATAL_ERROR "LAME configure failed; see ${LAME_CONFIG_DIR}/configure-error.log and config.log")
    endif()
endif()

set(LAME_SOURCES bitstream.c encoder.c fft.c gain_analysis.c id3tag.c lame.c
    newmdct.c presets.c psymodel.c quantize.c quantize_pvt.c reservoir.c set_get.c
    tables.c takehiro.c util.c vbrquantize.c VbrTag.c version.c mpglib_interface.c vector/xmm_quantize_sub.c)
list(TRANSFORM LAME_SOURCES PREPEND "${LAME_SOURCE_DIR}/libmp3lame/")
add_library(mp3lame SHARED ${LAME_SOURCES})
target_include_directories(mp3lame PUBLIC "${LAME_SOURCE_DIR}/include"
    PRIVATE "${LAME_CONFIG_DIR}" "${LAME_SOURCE_DIR}/libmp3lame")
target_compile_definitions(mp3lame PRIVATE HAVE_CONFIG_H)
target_link_libraries(mp3lame PRIVATE m)
add_library(toolchain_probe SHARED probe.c)
target_link_libraries(toolchain_probe PRIVATE mp3lame)
