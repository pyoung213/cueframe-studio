#include <stdint.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
char *cueframe_edit(const uint8_t *data, size_t length);
void cueframe_free(char *reply);
#ifdef __cplusplus
}
#endif
