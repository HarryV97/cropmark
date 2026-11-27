/* Test-only stand-in for bcryptprimitives.dll.
 *
 * Rust's standard library imports ProcessPrng from this DLL. Every supported Windows has it,
 * but Wine 8 does not, so the app will not start there. Build this and drop it next to
 * cropmark.exe to run the Windows binary under Wine for testing. Never ship it. */
#include <windows.h>
#include <stdlib.h>

__declspec(dllexport) BOOL WINAPI ProcessPrng(PBYTE data, SIZE_T len)
{
    for (SIZE_T i = 0; i < len; i++)
        data[i] = (BYTE)rand();
    return TRUE;
}
