/* SPDX-License-Identifier: MIT
 * Restrict compiler queries to Nodu's managed packages and profile compilers.
 * The standalone language server passes the build path as one argument.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <process.h>
#include <wchar.h>

/* _wspawnv joins the supplied arguments with spaces. Quote for the child's
 * Windows C runtime, including empty arguments and trailing backslashes. */
static wchar_t *quote_arg(const wchar_t *input) {
    wchar_t *quoted = malloc((2 * wcslen(input) + 3) * sizeof(*quoted));
    if (!quoted) return NULL;
    wchar_t *out = quoted;
    *out++ = L'"';
    while (*input) {
        size_t slashes = 0;
        while (*input == L'\\') { ++slashes; ++input; }
        if (!*input || *input == L'"') slashes *= 2;
        for (size_t i = 0; i < slashes; ++i) *out++ = L'\\';
        if (*input == L'"') *out++ = L'\\';
        if (*input) *out++ = *input++;
    }
    *out++ = L'"';
    *out = 0;
    return quoted;
}

int wmain(int argc, wchar_t **argv) {
    const wchar_t *real = _wgetenv(L"NODU_ARDUINO_CLANGD_REAL");
    const wchar_t *data = _wgetenv(L"NODU_ARDUINO_DATA");
    if (!real || !*real || !data || !*data || wcspbrk(data, L",\r\n")) {
        fputs("Arduino clangd environment unavailable\n", stderr); return 2;
    }
    const size_t size = wcslen(data) * 2 + 64;
    wchar_t *flag = malloc(size * sizeof(*flag));
    wchar_t **args = calloc((size_t)argc + 2, sizeof(*args));
    int result = 2, used = 0;
    if (!flag || !args) goto done;
    if (swprintf(flag, size, L"--query-driver=%ls/packages/**,%ls/internal/**", data, data) < 0) goto done;
    for (wchar_t *p = flag; *p; ++p) if (*p == L'\\') *p = L'/';
    for (int i = 0; i <= argc; ++i) {
        const wchar_t *arg = i == 0 ? real : (i == argc ? flag : argv[i]);
        if (i && i < argc && (!wcsncmp(arg, L"-query-driver=", 14) || !wcsncmp(arg, L"--query-driver=", 15))) continue;
        args[used] = quote_arg(arg);
        if (!args[used]) goto done;
        ++used;
    }
    result = (int)_wspawnv(_P_WAIT, real, (const wchar_t *const *)args);
done:
    for (int i = 0; i < used; ++i) free(args[i]);
    free(flag); free(args);
    return result < 0 ? 2 : result;
}
#else
#include <unistd.h>
int main(int argc, char **argv) {
    const char *real = getenv("NODU_ARDUINO_CLANGD_REAL");
    const char *data = getenv("NODU_ARDUINO_DATA");
    if (!real || !*real || !data || !*data || strpbrk(data, ",\r\n")) {
        fputs("Arduino clangd environment unavailable\n", stderr); return 2;
    }
    size_t size = strlen(data) * 2 + 64;
    char *flag = malloc(size);
    char **args = calloc((size_t)argc + 2, sizeof(*args));
    if (!flag || !args) { free(flag); free(args); return 2; }
    snprintf(flag, size, "--query-driver=%s/packages/**,%s/internal/**", data, data);
    for (char *p = flag; *p; ++p) if (*p == '\\') *p = '/';
    int used = 0;
    args[used++] = (char *)real;
    for (int i = 1; i < argc; ++i) {
        if (!strncmp(argv[i], "-query-driver=", 14) || !strncmp(argv[i], "--query-driver=", 15)) continue;
        args[used++] = argv[i];
    }
    args[used] = flag;
    execv(real, args); perror("clangd"); free(flag); free(args); return 2;
}
#endif
