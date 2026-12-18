#pragma once
#include <stdbool.h>
#include <stdint.h>

// Use on the main thread. Keep the layer alive until detach.
typedef struct KardynGame KardynGame;
KardynGame *kardyn_open(const char *path);
bool kardyn_attach(KardynGame *, void *layer, uint32_t width, uint32_t height,
                   float scale, float left, float top, float right, float bottom);
void kardyn_touch(KardynGame *, uint64_t id, int32_t phase, float x, float y);
int64_t kardyn_step(KardynGame *, uint64_t nanos);
void kardyn_detach(KardynGame *);
void kardyn_close(KardynGame *);
