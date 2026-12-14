#pragma once
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
// 0 JSON plan, 1 engine rejection code, 2 bridge failure. UTF-8, no terminator.
typedef struct { int32_t status; const uint8_t *bytes; size_t len; } AppSDKReplyV1;
// Borrow one immutable readable buffer until return. Pass a non-null address even for len=0.
AppSDKReplyV1 appsdk_v1_decide_json(const uint8_t *input, size_t len);
// Release the original reply exactly once after reading, including on errors.
void appsdk_v1_release(AppSDKReplyV1 reply);
#ifdef __cplusplus
}
#endif
