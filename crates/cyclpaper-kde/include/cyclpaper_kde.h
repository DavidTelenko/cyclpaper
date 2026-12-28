#ifndef CYCLPAPER_KDE_H
#define CYCLPAPER_KDE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct CyclpaperKdeHost cyclpaper_kde_host_t;

typedef struct CyclpaperKdeFrame {
    const uint8_t *rgba;
    uint32_t width;
    uint32_t height;
    uint32_t stride;
} cyclpaper_kde_frame_t;

cyclpaper_kde_host_t *cyclpaper_kde_host_new(
    const char *path,
    const char *variant,
    const char *socket_path,
    uint32_t fps_cap,
    bool pause_on_fullscreen,
    bool enable_ipc,
    char *err_buf,
    size_t err_len
);

void cyclpaper_kde_host_free(cyclpaper_kde_host_t *host);

bool cyclpaper_kde_host_apply(
    cyclpaper_kde_host_t *host,
    const char *path,
    const char *variant,
    char *err_buf,
    size_t err_len
);

void cyclpaper_kde_host_set_occluded(cyclpaper_kde_host_t *host, bool occluded);

bool cyclpaper_kde_host_tick(cyclpaper_kde_host_t *host, double dt_secs);

bool cyclpaper_kde_host_render(
    cyclpaper_kde_host_t *host,
    cyclpaper_kde_frame_t *out_frame
);

bool cyclpaper_kde_host_ipc_active(const cyclpaper_kde_host_t *host);

uint32_t cyclpaper_kde_host_fps_cap(const cyclpaper_kde_host_t *host);

bool cyclpaper_kde_host_is_paused(const cyclpaper_kde_host_t *host);

#ifdef __cplusplus
}
#endif

#endif /* CYCLPAPER_KDE_H */
