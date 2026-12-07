#ifndef PUDDING_NATIVE_PLUGIN_H
#define PUDDING_NATIVE_PLUGIN_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Pudding owns all buffers. Use them only while this synchronous call is active.
 * Input is UTF-8 JSON. Return 0 with UTF-8 JSON or a nonzero status with an optional
 * UTF-8 error message. Set *written to the byte count, excluding any terminator.
 * Do not write past capacity, retain pointers or let exceptions cross this boundary.
 */
__declspec(dllexport) int32_t __cdecl pudding_plugin_v1(
    const uint8_t *request, size_t request_len,
    uint8_t *response, size_t capacity, size_t *written);

#ifdef __cplusplus
}
#endif

#endif
