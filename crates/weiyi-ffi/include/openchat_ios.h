#ifndef OPENCHAT_IOS_H
#define OPENCHAT_IOS_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct WeiYiClientHandle WeiYiClientHandle;

/* The key is supplied by the native iOS Keychain layer and must be 32 bytes. */
WeiYiClientHandle* openchat_ios_open(const char* path, const uint8_t* key, size_t key_len);

/* Returned UTF-8 JSON is owned by Rust; release it with weiyi_core_free_string. */
char* openchat_ios_step(WeiYiClientHandle* handle, const char* event_json);
void openchat_ios_close(WeiYiClientHandle* handle);

/* Returned strings are owned by Rust; release them with weiyi_core_free_string. */
char* openchat_ios_qr_modules(const char* code);
char* openchat_ios_qr_read(const uint8_t* y, size_t width, size_t height);

void weiyi_core_free_string(char* ptr);

#ifdef __cplusplus
}
#endif

#endif /* OPENCHAT_IOS_H */
