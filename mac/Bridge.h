#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

int32_t sh_pair(const uint8_t *code, uint32_t ip, uint8_t *key);
bool sh_start(const uint8_t *key, uint32_t tailscaleIP, bool enabled);
void sh_enable(bool enabled);
bool sh_quiet(void);
uint8_t sh_status(void);
uint32_t sh_blocks(void);
void sh_submit(const float *left, const float *right, size_t frames, uint32_t rate);
