/* A library that speaks another kdlith-abi version: it exports only
 * kdlith_abi_version, answering 2, for the core-abi scenario. The Go
 * runtime must refuse it before it looks up anything else. */
#include <stdint.h>

uint32_t kdlith_abi_version(void) { return 2; }
