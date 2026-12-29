#ifndef VECTOR_FFI_H
#define VECTOR_FFI_H

#include <stdint.h>

typedef struct VectorHandle VectorHandle;

VectorHandle *vector_open(const char *path);
char *vector_open_error(void);
void vector_close(VectorHandle *handle);
char *vector_snapshot(VectorHandle *handle);
char *vector_command(VectorHandle *handle, const char *command);
void vector_string_free(char *text);

#endif
