// Exercise the Windows helper on Linux without starting an editor or a Wine server.
// cc -Wall -Wextra tests/font-change-test.c -o /tmp/font-change-test && /tmp/font-change-test
#include <assert.h>
#include <setjmp.h>
#include <string.h>
#include "../src/font-change.c"

static jmp_buf done;
static WCHAR *args[] = {u"helper", u"3", u"C:\\windows\\Fonts\\NuxApps-test.ttf"};
static int writes, reject, conflict, hung, posted, sent;

WINAPI WCHAR *GetCommandLineW(void) { return args[0]; }
WINAPI WCHAR **CommandLineToArgvW(WCHAR *line, int *n)
{
    assert(line == args[0]);
    *n = 3;
    return args;
}
WINAPI int lstrlenW(const WCHAR *s) { int n = 0; while (s[n]) ++n; return n; }
WINAPI int lstrcmpiW(const WCHAR *a, const WCHAR *b)
{
    while (*a && *a == *b) { ++a; ++b; }
    return *a - *b;
}
WINAPI int AddFontResourceW(const WCHAR *path)
{
    assert(!sent && path == args[2]);
    return !reject;
}
WINAPI int RegOpenKeyExW(void *root, const WCHAR *name, unsigned opts, unsigned mask, void **key)
{
    assert(root == HKLM && !opts && mask == 3);
    assert(!lstrcmpiW(name, u"Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts"));
    *key = root;
    return 0;
}
WINAPI int RegQueryValueExW(void *key, const WCHAR *name, void *unused, unsigned *type,
                            void *buf, unsigned *size)
{
    assert(key == HKLM && !unused && *size >= sizeof(u"other.ttf"));
    assert(!lstrcmpiW(name, u"NuxApps-test.ttf (TrueType)"));
    if (!conflict) return ERROR_FILE_NOT_FOUND;
    *type = REG_SZ;
    memcpy(buf, u"other.ttf", sizeof(u"other.ttf"));
    return 0;
}
WINAPI int RegSetValueExW(void *key, const WCHAR *name, unsigned unused, unsigned type,
                          const void *buf, unsigned size)
{
    assert(!sent && key == HKLM && !unused && type == REG_SZ);
    assert(!lstrcmpiW(name, u"NuxApps-test.ttf (TrueType)"));
    assert(size == sizeof(u"NuxApps-test.ttf") && !lstrcmpiW(buf, u"NuxApps-test.ttf"));
    ++writes;
    return 0;
}
WINAPI int RegCloseKey(void *key) { assert(key == HKLM); return 0; }
WINAPI int EnumWindows(int (WINAPI *callback)(void *, long long), long long wanted)
{
    for (UINT_PTR i = 1; i <= 3; ++i) callback((void *)i, wanted);
    return 1;
}
WINAPI unsigned GetWindowThreadProcessId(void *w, unsigned *pid) { return *pid = (UINT_PTR)w; }
WINAPI int IsWindowVisible(void *w) { return w != NULL; }
WINAPI void *OpenProcess(unsigned access, int inherit, unsigned pid)
{
    assert(access == PROCESS_QUERY_LIMITED_INFORMATION && !inherit);
    return (void *)(UINT_PTR)pid;
}
WINAPI int QueryFullProcessImageNameW(void *p, unsigned flags, WCHAR *out, unsigned *n)
{
    const WCHAR *name = p == (void *)1 ? u"C:\\Adobe Premiere Pro.exe" :
                        p == (void *)2 ? u"C:\\AfterFX.exe" : u"explorer.exe";
    assert(!flags && *n > (unsigned)lstrlenW(name));
    *n = lstrlenW(name);
    memcpy(out, name, (*n + 1) * sizeof(WCHAR));
    return 1;
}
WINAPI int CloseHandle(void *p) { return p != NULL; }
WINAPI long long SendMessageTimeoutW(void *window, unsigned msg, UINT_PTR w, long long l,
                                     unsigned flags, unsigned ms, UINT_PTR *result)
{
    assert(msg == WM_FONTCHANGE && !w && !l && flags == SMTO_ABORTIFHUNG && ms <= 1000 && result);
    assert(window == (void *)1 || window == (void *)2);
    sent |= (UINT_PTR)window;
    return !(hung & (UINT_PTR)window);
}
WINAPI int PostMessageW(void *window, unsigned msg, UINT_PTR w, long long l)
{
    assert(msg == WM_FONTCHANGE && !w && !l);
    posted |= (UINT_PTR)window;
    return 1;
}
WINAPI void ExitProcess(unsigned status) { longjmp(done, status + 1); }

static void check(WCHAR *mask, int expected)
{
    args[1] = mask;
    replied = writes = sent = posted = 0;
    int status = setjmp(done);
    if (!status) start();
    assert(status == expected + 1);
    assert(writes == !(conflict || reject));
    assert(sent == mask[0] - '0' && posted == (sent & hung));
}

int main(void)
{
    check(u"3", 0);
    check(u"1", 0);
    check(u"2", 0);
    hung = 1;
    check(u"3", 9);
    hung = 2;
    check(u"3", 10);
    hung = 3;
    check(u"3", 11);
    hung = 0;
    conflict = 1;
    check(u"3", 5);
    conflict = 0;
    reject = 1;
    check(u"3", 4);
}
