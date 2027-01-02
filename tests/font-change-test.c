// Exercise the Windows helper on Linux without starting an editor or a Wine server.
// cc -Wall -Wextra tests/font-change-test.c -o /tmp/font-change-test && /tmp/font-change-test
#include <assert.h>
#include <setjmp.h>
#include <stdlib.h>
#include <string.h>
#include "../src/font-change.c"

static jmp_buf done;
static WCHAR *args[] = {u"helper", u"3", u"C:\\windows\\Fonts\\NuxApps-test.ttf"};
static int writes, reject, conflict;
// Editors (1 Premiere, 2 After Effects) whose text engine has its window class,
// whose process can't be entered, and that have reloaded their fonts.
static int engine, closed, refreshed, added, allocated;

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
    // The editor gets its own copy of the path.
    assert(!lstrcmpiW(path, args[2]));
    added += path != args[2];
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
    assert(!refreshed && key == HKLM && !unused && type == REG_SZ);
    assert(!lstrcmpiW(name, u"NuxApps-test.ttf (TrueType)"));
    assert(size == sizeof(u"NuxApps-test.ttf") && !lstrcmpiW(buf, u"NuxApps-test.ttf"));
    ++writes;
    return 0;
}
WINAPI int RegCloseKey(void *key) { assert(key == HKLM); return 0; }
WINAPI int EnumWindows(int (WINAPI *callback)(void *, long long), long long wanted)
{
    for (UINT_PTR i = 1; i <= 3; ++i) callback((void *)i, wanted);
    for (UINT_PTR i = 1; i <= 3; ++i) callback((void *)(i + 16), wanted);
    return 1;
}
WINAPI unsigned GetWindowThreadProcessId(void *w, unsigned *pid) { return *pid = (UINT_PTR)w & 15; }
WINAPI void *OpenProcess(unsigned access, int inherit, unsigned pid)
{
    assert(!inherit);
    if (access == PROCESS_RUN_INSIDE) return closed & pid ? NULL : (void *)(UINT_PTR)pid;
    assert(access == PROCESS_QUERY_LIMITED_INFORMATION);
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
// The editor's copies of the DLLs are at another address, like after a relocation.
#define MOVED 0x100000000000ULL
WINAPI void *GetModuleHandleW(const WCHAR *name) { return (void *)(!lstrcmpiW(name, u"gdi32.dll") ? 0x1000ULL : !lstrcmpiW(name, u"user32.dll") ? 0x2000ULL : 0x3000ULL); }
WINAPI void *GetProcAddress(void *module, const char *name) { return (char *)module + strlen(name); }
WINAPI int K32EnumProcessModules(void *p, void **out, unsigned n, unsigned *bytes)
{
    assert(p && n >= 24);
    out[0] = (void *)(MOVED + 0x1000);
    out[1] = (void *)(MOVED + 0x2000);
    out[2] = (void *)(MOVED + 0x3000);
    *bytes = 24;
    return 1;
}
WINAPI unsigned K32GetModuleBaseNameW(void *p, void *module, WCHAR *out, unsigned n)
{
    const WCHAR *name = module == (void *)(MOVED + 0x1000) ? u"gdi32.dll" :
                        module == (void *)(MOVED + 0x2000) ? u"user32.dll" : u"kernel32.dll";
    assert(p && n > 12);
    memcpy(out, name, (lstrlenW(name) + 1) * sizeof(WCHAR));
    return lstrlenW(name);
}
WINAPI void *VirtualAllocEx(void *p, void *at, UINT_PTR size, unsigned type, unsigned access)
{
    assert(p && !at && type == MEM_COMMIT_RESERVE && access == PAGE_EXECUTE_READWRITE);
    ++allocated;
    return calloc(1, size);
}
WINAPI int VirtualFreeEx(void *p, void *at, UINT_PTR size, unsigned type)
{
    assert(p && !size && type == MEM_RELEASE);
    --allocated;
    free(at);
    return 1;
}
WINAPI int WriteProcessMemory(void *p, void *to, const void *from, UINT_PTR n, UINT_PTR *done)
{
    assert(p && !done);
    memcpy(to, from, n);
    return 1;
}
static unsigned entered;
static WINAPI void *own_module(const WCHAR *name) { assert(!name); return (void *)0x140000000ULL; }
static WINAPI int class_info(void *instance, const WCHAR *name, struct window_class *out)
{
    assert(instance == own_module(0) && !lstrcmpiW(name, u"CoolTypeFontChange") && out->size == 80);
    out->procedure = 77;
    return engine & entered;
}
static WINAPI long long call_window(UINT_PTR procedure, void *w, unsigned msg, UINT_PTR a, long long b)
{
    assert(added && procedure == 77 && !w && msg == WM_FONTCHANGE && !a && !b);
    assert(!(refreshed & entered)); // Once per editor, however many windows it has.
    refreshed |= entered;
    return 0;
}
static unsigned thread_result;
WINAPI void *CreateRemoteThread(void *p, void *a, UINT_PTR b, void *code, void *arg, unsigned c, unsigned *d)
{
    struct inside in = *(struct inside *)arg;
    assert(p && !a && !b && !c && !d && code == (char *)arg + sizeof(in));
    assert(!memcmp(code, (void *)inside_editor, 16));
    assert(in.add == (void *)(MOVED + 0x1000 + strlen("AddFontResourceW")));
    assert(in.module == (void *)(MOVED + 0x3000 + strlen("GetModuleHandleW")));
    assert(in.call == (void *)(MOVED + 0x2000 + strlen("CallWindowProcW")));
    in.add = AddFontResourceW;
    in.module = own_module;
    in.class_info = class_info;
    entered = (UINT_PTR)p;
    in.call = call_window;
    thread_result = inside_editor(&in);
    return p;
}
WINAPI unsigned WaitForSingleObject(void *thread, unsigned ms) { assert(thread && ms <= 5000); return 0; }
WINAPI int GetExitCodeThread(void *thread, unsigned *result) { assert(thread); *result = thread_result; return 1; }
WINAPI void ExitProcess(unsigned status) { longjmp(done, status + 1); }

static void check(WCHAR *mask, int expected)
{
    args[1] = mask;
    reloaded = seen_count = writes = refreshed = added = 0;
    int status = setjmp(done);
    if (!status) start();
    assert(status == expected + 1);
    assert(writes == !(conflict || reject));
    assert(refreshed == ((mask[0] - '0') & engine & ~closed) && !allocated);
}

int main(void)
{
    engine = 3;
    check(u"1", 0);
    check(u"2", 0);
    check(u"3", 0);
    // Only an editor that reloaded its fonts counts.
    engine = 2;
    check(u"1", 9);
    check(u"3", 9);
    engine = 0;
    check(u"3", 11);
    engine = 3;
    closed = 2;
    check(u"1", 0);
    check(u"3", 10);
    closed = 0;
    conflict = 1;
    check(u"3", 5);
    conflict = 0;
    reject = 1;
    check(u"3", 4);
}
