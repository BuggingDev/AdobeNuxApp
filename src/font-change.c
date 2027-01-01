// Send one font notification per Wine desktop after registering the new files.
// This small Windows helper uses the x64 Windows ABI without a C runtime.
#define WINAPI __attribute__((ms_abi))
#define WM_FONTCHANGE 0x001d
#define SMTO_ABORTIFHUNG 2
#define PROCESS_QUERY_LIMITED_INFORMATION 0x1000
#define HKLM ((void *)-2147483646LL)
#define KEY_QUERY_VALUE 1
#define KEY_SET_VALUE 2
#define REG_SZ 1
#define ERROR_FILE_NOT_FOUND 2

typedef unsigned short WCHAR;
typedef unsigned long long UINT_PTR;
extern WINAPI WCHAR *GetCommandLineW(void);
extern WINAPI WCHAR **CommandLineToArgvW(WCHAR *, int *);
extern WINAPI int AddFontResourceW(const WCHAR *);
extern WINAPI int PostMessageW(void *, unsigned, UINT_PTR, long long);
extern WINAPI void ExitProcess(unsigned);
extern WINAPI int lstrcmpiW(const WCHAR *, const WCHAR *);
extern WINAPI int lstrlenW(const WCHAR *);
extern WINAPI int RegOpenKeyExW(void *, const WCHAR *, unsigned, unsigned, void **);
extern WINAPI int RegQueryValueExW(void *, const WCHAR *, void *, unsigned *, void *, unsigned *);
extern WINAPI int RegSetValueExW(void *, const WCHAR *, unsigned, unsigned, const void *, unsigned);
extern WINAPI int RegCloseKey(void *);
extern WINAPI int EnumWindows(int (WINAPI *)(void *, long long), long long);
extern WINAPI unsigned GetWindowThreadProcessId(void *, unsigned *);
extern WINAPI int IsWindowVisible(void *);
extern WINAPI void *OpenProcess(unsigned, int, unsigned);
extern WINAPI int QueryFullProcessImageNameW(void *, unsigned, WCHAR *, unsigned *);
extern WINAPI int CloseHandle(void *);
extern WINAPI long long SendMessageTimeoutW(void *, unsigned, UINT_PTR, long long, unsigned, unsigned, UINT_PTR *);

static const WCHAR *filename(const WCHAR *path)
{
    const WCHAR *name = path;
    for (; *path; ++path) if (*path == '\\' || *path == '/') name = path + 1;
    return name;
}

// DirectWrite enumerates registered font files. Keep our own value names and
// never replace another installation's entry, even on a manual retry.
static int register_file(void *key, const WCHAR *path)
{
    const WCHAR *file = filename(path);
    WCHAR value[128], previous[260] = {0};
    int n = lstrlenW(file);
    if (n < 5 || n > 100) return 0;
    const WCHAR *suffix = !lstrcmpiW(file + n - 4, u".otf") ? u" (OpenType)" : u" (TrueType)";
    for (int i = 0; i < n; ++i) value[i] = file[i];
    do { value[n++] = *suffix; } while (*suffix++);

    unsigned type, size = sizeof(previous) - sizeof(WCHAR);
    int status = RegQueryValueExW(key, value, 0, &type, previous, &size);
    if (!status && (type != REG_SZ || lstrcmpiW(previous, file))) return 0;
    if (status && status != ERROR_FILE_NOT_FOUND) return 0;
    return !RegSetValueExW(key, value, 0, REG_SZ, file, (lstrlenW(file) + 1) * sizeof(WCHAR));
}

static unsigned replied;
static WINAPI int notify(void *window, long long wanted)
{
    unsigned pid = 0;
    GetWindowThreadProcessId(window, &pid);
    if (!pid) return 1;
    void *process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if (!process) return 1;
    WCHAR path[1024];
    unsigned length = 1024;
    int ok = QueryFullProcessImageNameW(process, 0, path, &length);
    CloseHandle(process);
    if (!ok) return 1;
    const WCHAR *name = filename(path);
    unsigned editor = !lstrcmpiW(name, u"Adobe Premiere Pro.exe") ? 1 :
                      !lstrcmpiW(name, u"AfterFX.exe") ? 2 : 0;
    if (!(wanted & editor)) return 1;

    // Don't wait on editors that are busy rendering or showing a modal dialog.
    UINT_PTR result;
    if (!(replied & editor) && IsWindowVisible(window) &&
        SendMessageTimeoutW(window, WM_FONTCHANGE, 0, 0, SMTO_ABORTIFHUNG, 750, &result))
        replied |= editor;
    else
        PostMessageW(window, WM_FONTCHANGE, 0, 0);
    return 1;
}

WINAPI void start(void)
{
    int count = 0;
    WCHAR **args = CommandLineToArgvW(GetCommandLineW(), &count);
    if (!args || count < 3 || args[1][0] < '1' || args[1][0] > '3' || args[1][1]) ExitProcess(2);
    unsigned wanted = args[1][0] - '0';
    void *key = 0;
    if (RegOpenKeyExW(HKLM, u"Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts",
                      0, KEY_QUERY_VALUE | KEY_SET_VALUE, &key)) ExitProcess(3);
    unsigned failed = 0;
    for (int i = 2; i < count; ++i) {
        if (!AddFontResourceW(args[i])) failed = 4;
        else if (!register_file(key, args[i])) failed = 5;
    }
    RegCloseKey(key);
    EnumWindows(notify, wanted);
    ExitProcess(failed ? failed : (wanted == replied ? 0 : 8 + (wanted & ~replied)));
}
