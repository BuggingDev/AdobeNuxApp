// Register new font files and have the open editors reload their font lists.
// This small Windows helper uses the x64 Windows ABI without a C runtime.
#define WINAPI __attribute__((ms_abi))
#define WM_FONTCHANGE 0x001d
#define PROCESS_QUERY_LIMITED_INFORMATION 0x1000
// Create a thread, query, and read, write and allocate memory.
#define PROCESS_RUN_INSIDE 0x043a
#define MEM_COMMIT_RESERVE 0x3000
#define MEM_RELEASE 0x8000
#define PAGE_EXECUTE_READWRITE 0x40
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
extern WINAPI void ExitProcess(unsigned);
extern WINAPI int lstrcmpiW(const WCHAR *, const WCHAR *);
extern WINAPI int lstrlenW(const WCHAR *);
extern WINAPI int RegOpenKeyExW(void *, const WCHAR *, unsigned, unsigned, void **);
extern WINAPI int RegQueryValueExW(void *, const WCHAR *, void *, unsigned *, void *, unsigned *);
extern WINAPI int RegSetValueExW(void *, const WCHAR *, unsigned, unsigned, const void *, unsigned);
extern WINAPI int RegCloseKey(void *);
extern WINAPI int EnumWindows(int (WINAPI *)(void *, long long), long long);
extern WINAPI unsigned GetWindowThreadProcessId(void *, unsigned *);
extern WINAPI void *OpenProcess(unsigned, int, unsigned);
extern WINAPI int QueryFullProcessImageNameW(void *, unsigned, WCHAR *, unsigned *);
extern WINAPI int CloseHandle(void *);

extern WINAPI void *GetModuleHandleW(const WCHAR *);
extern WINAPI void *GetProcAddress(void *, const char *);
extern WINAPI int K32EnumProcessModules(void *, void **, unsigned, unsigned *);
extern WINAPI unsigned K32GetModuleBaseNameW(void *, void *, WCHAR *, unsigned);
extern WINAPI void *VirtualAllocEx(void *, void *, UINT_PTR, unsigned, unsigned);
extern WINAPI int VirtualFreeEx(void *, void *, UINT_PTR, unsigned);
extern WINAPI int WriteProcessMemory(void *, void *, const void *, UINT_PTR, UINT_PTR *);
extern WINAPI void *CreateRemoteThread(void *, void *, UINT_PTR, void *, void *, unsigned, unsigned *);
extern WINAPI unsigned WaitForSingleObject(void *, unsigned);
extern WINAPI int GetExitCodeThread(void *, unsigned *);

static WCHAR **fonts;
static int font_count;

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

// Adobe's text engine, CoolType, waits for WM_FONTCHANGE in a hidden window. In
// Premiere that window belongs to a thread that never reads messages and may have
// ended, which removes the window. Wine also keeps one font list per process,
// filled when the process starts. So nothing sent from outside is enough.
// A short thread inside the editor adds the files to that list and then calls the
// window procedure, which has the editor reload its fonts. It is taken from the
// window class, which stays when the window is gone.
struct window_class {
    unsigned size, style;
    UINT_PTR procedure;
    int class_extra, window_extra;
    void *instance, *icon, *cursor, *background;
    const WCHAR *menu, *name;
    void *small_icon;
};
struct inside {
    int (WINAPI *add)(const WCHAR *);
    void *(WINAPI *module)(const WCHAR *);
    int (WINAPI *class_info)(void *, const WCHAR *, struct window_class *);
    long long (WINAPI *call)(UINT_PTR, void *, unsigned, UINT_PTR, long long);
    const WCHAR *paths; // Each path ends with a zero, the list with an empty path.
    struct window_class found;
    WCHAR class_name[20];
};

// Copied into the editor: no globals, no direct calls. The linker sorts the
// sections by name, so the function after it marks its end.
__attribute__((section(".text$y"), noinline))
static WINAPI unsigned inside_editor(struct inside *in)
{
    for (const WCHAR *path = in->paths; *path; ++path) {
        in->add(path);
        while (*path) ++path;
    }
    if (!in->class_info(in->module(0), in->class_name, &in->found) || !in->found.procedure) return 1;
    in->call(in->found.procedure, 0, WM_FONTCHANGE, 0, 0);
    return 2;
}
__attribute__((section(".text$z"), noinline, used))
static void inside_editor_end(void) { __asm__ volatile(""); }

// The address of a function in the editor, where its DLL can have another base.
static void *address_in(void *process, const WCHAR *dll, const char *function)
{
    static void *modules[1024]; // Too large for a stack without probes.
    void *here = GetModuleHandleW(dll), *address = here ? GetProcAddress(here, function) : 0;
    unsigned bytes = 0;
    if (!address || !K32EnumProcessModules(process, modules, sizeof(modules), &bytes)) return 0;
    if (bytes > sizeof(modules)) bytes = sizeof(modules);
    for (unsigned i = 0; i < bytes / sizeof(*modules); ++i) {
        WCHAR name[64];
        if (K32GetModuleBaseNameW(process, modules[i], name, 64) && !lstrcmpiW(name, dll))
            return (char *)modules[i] + ((char *)address - (char *)here);
    }
    return 0;
}

static int reload_inside(unsigned pid)
{
    void *process = OpenProcess(PROCESS_RUN_INSIDE, 0, pid);
    if (!process) return 0;
    struct inside in = {
        address_in(process, u"gdi32.dll", "AddFontResourceW"),
        address_in(process, u"kernel32.dll", "GetModuleHandleW"),
        address_in(process, u"user32.dll", "GetClassInfoExW"),
        address_in(process, u"user32.dll", "CallWindowProcW"),
        0, { .size = sizeof(struct window_class) }, u"CoolTypeFontChange" };
    UINT_PTR code = (char *)inside_editor_end - (char *)inside_editor, size = sizeof(in) + code + 2 * sizeof(WCHAR);
    for (int i = 0; i < font_count; ++i) size += (lstrlenW(fonts[i]) + 1) * sizeof(WCHAR);

    unsigned result = 0;
    char *memory = in.add && in.module && in.class_info && in.call && code && code < 2048
        ? VirtualAllocEx(process, 0, size, MEM_COMMIT_RESERVE, PAGE_EXECUTE_READWRITE) : 0;
    if (memory) {
        // New pages are zero, which ends the list of paths.
        char *path = memory + sizeof(in) + code + (code & 1);
        in.paths = (const WCHAR *)path;
        int ok = WriteProcessMemory(process, memory, &in, sizeof(in), 0)
            && WriteProcessMemory(process, memory + sizeof(in), (void *)inside_editor, code, 0);
        for (int i = 0; ok && i < font_count; ++i) {
            unsigned bytes = (lstrlenW(fonts[i]) + 1) * sizeof(WCHAR);
            ok = WriteProcessMemory(process, path, fonts[i], bytes, 0);
            path += bytes;
        }
        void *thread = ok ? CreateRemoteThread(process, 0, 0, memory + sizeof(in), memory, 0, 0) : 0;
        // Leave the memory alone while the thread may still use it.
        if (!thread || !WaitForSingleObject(thread, 5000)) {
            if (thread) GetExitCodeThread(thread, &result);
            VirtualFreeEx(process, memory, 0, MEM_RELEASE);
        }
        if (thread) CloseHandle(thread);
    }
    CloseHandle(process);
    return result == 2;
}

static unsigned editor_of(unsigned pid)
{
    void *process = pid ? OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) : 0;
    if (!process) return 0;
    WCHAR path[1024];
    unsigned length = 1024;
    int ok = QueryFullProcessImageNameW(process, 0, path, &length);
    CloseHandle(process);
    if (!ok) return 0;
    const WCHAR *name = filename(path);
    return !lstrcmpiW(name, u"Adobe Premiere Pro.exe") ? 1 : !lstrcmpiW(name, u"AfterFX.exe") ? 2 : 0;
}

static unsigned reloaded, seen[64], seen_count;
static WINAPI int reload(void *window, long long wanted)
{
    unsigned pid = 0;
    GetWindowThreadProcessId(window, &pid);
    for (unsigned i = 0; i < seen_count; ++i) if (seen[i] == pid) return 1;
    if (seen_count < 64) seen[seen_count++] = pid;
    unsigned editor = editor_of(pid);
    if ((wanted & editor) && reload_inside(pid)) reloaded |= editor;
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
    fonts = args + 2;
    font_count = count - 2;
    EnumWindows(reload, wanted);
    ExitProcess(failed ? failed : (wanted == reloaded ? 0 : 8 + (wanted & ~reloaded)));
}
