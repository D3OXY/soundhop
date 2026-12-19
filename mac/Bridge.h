#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

typedef struct { uint32_t ip; char name[16]; } NearbyPC;
size_t sh_discover(NearbyPC *pcs, size_t capacity);
int32_t sh_pair(const uint8_t *code, uint32_t ip, bool selected, uint8_t *key);
bool sh_start(const uint8_t *key, uint32_t tailscaleIP, bool enabled);
void sh_enable(bool enabled);
bool sh_quiet(void);
uint8_t sh_status(void);
uint32_t sh_blocks(void);
void sh_submit(const float *left, const float *right, size_t frames, uint32_t rate);
void sh_mic(bool request);
bool sh_mic_receiving(void);
void sh_mic_render(float *output, size_t frames);
typedef struct { uint32_t repairs, skipped, underruns, maxGapMs; } MicStats;
MicStats sh_mic_take_stats(void);
