/* C smoke 程序：验证 start / query / shutdown / last_error 主链路与预期取值 */
#include <stdio.h>
#include <stdint.h>
#include "isledesk.h"

static int check(int64_t got, int64_t want, const char *name) {
    if (got != want) {
        fprintf(stderr, "FAIL %s: got %lld, want %lld\n", name, (long long)got, (long long)want);
        return 1;
    }
    printf("ok %s = %lld\n", name, (long long)got);
    return 0;
}

int main(void) {
    uint32_t v = isledesk_version();
    printf("version = 0x%06x (%u.%u.%u)\n", v,
           ISLEDESK_VERSION_DECODE_MAJOR(v), ISLEDESK_VERSION_DECODE_MINOR(v),
           ISLEDESK_VERSION_DECODE_PATCH(v));

    uint64_t h = isledesk_start("{\"dock\":{\"material\":\"pixel\",\"position\":\"bottom\","
                                "\"enabled\":true},\"appearance\":{\"altitude_deg\":-10}}");
    if (h == 0) {
        fprintf(stderr, "start failed, last_error=%d\n", isledesk_last_error());
        return 1;
    }

    int rc = 0;
    rc |= check(isledesk_query_state(h, ISLEDESK_QUERY_MATERIAL),  ISLEDESK_MATERIAL_PIXEL, "material");
    rc |= check(isledesk_query_state(h, ISLEDESK_QUERY_DOCK_EDGE), ISLEDESK_EDGE_BOTTOM,   "edge");
    rc |= check(isledesk_query_state(h, ISLEDESK_QUERY_VISIBLE),  1,                        "visible");
    rc |= check(isledesk_query_state(h, ISLEDESK_QUERY_LUMINANCE), 1000,                     "luminance");

    if (isledesk_shutdown(h) != ISLEDESK_OK) {
        fprintf(stderr, "shutdown failed\n");
        return 1;
    }

    rc |= check(isledesk_query_state(h, ISLEDESK_QUERY_VISIBLE),
                ISLEDESK_E_INVALID_HANDLE, "after-shutdown query");
    return rc;
}
