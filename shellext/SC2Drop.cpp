// Extensión de arrastrar y soltar, basada en SC2C++/DDShellExt (GPL).
#include <windows.h>
#include <shlobj.h>
#include <shellapi.h>
#include <string>
#include <new>

static const CLSID CLSID_SC2 = {0x7B1E5C2A, 0x9D34, 0x4F6B, {0xA8, 0xC1, 0x2E, 0x5D, 0x90, 0xB4, 0x7F, 0x13}};
static HINSTANCE g_module;
static LONG g_refs;

static std::wstring DataDir() {
    wchar_t buf[MAX_PATH] = L"";
    GetEnvironmentVariableW(L"APPDATA", buf, MAX_PATH);
    return std::wstring(buf) + L"\\SuperCopier2";
}

static bool SameVolume(const std::wstring& a, const std::wstring& b) {
    wchar_t va[MAX_PATH] = L"", vb[MAX_PATH] = L"";
    if (!GetVolumePathNameW(a.c_str(), va, MAX_PATH) || !GetVolumePathNameW(b.c_str(), vb, MAX_PATH)) return false;
    return lstrcmpiW(va, vb) == 0;
}

class DropExt : public IShellExtInit, public IContextMenu {
    LONG refs = 1;
    std::wstring dest, files, first;
    bool fromExplorer = false;
public:
    DropExt() { InterlockedIncrement(&g_refs); }
    virtual ~DropExt() { InterlockedDecrement(&g_refs); }

    STDMETHODIMP QueryInterface(REFIID id, void** out) override {
        if (id == IID_IUnknown || id == IID_IShellExtInit) *out = static_cast<IShellExtInit*>(this);
        else if (id == IID_IContextMenu) *out = static_cast<IContextMenu*>(this);
        else { *out = nullptr; return E_NOINTERFACE; }
        AddRef();
        return S_OK;
    }
    STDMETHODIMP_(ULONG) AddRef() override { return InterlockedIncrement(&refs); }
    STDMETHODIMP_(ULONG) Release() override {
        LONG n = InterlockedDecrement(&refs);
        if (n == 0) delete this;
        return n;
    }

    STDMETHODIMP Initialize(PCIDLIST_ABSOLUTE folder, IDataObject* data, HKEY) override {
        wchar_t path[MAX_PATH] = L"";
        if (!folder || !data || !SHGetPathFromIDListW(folder, path)) return E_FAIL;
        dest = path;
        files.clear();
        first.clear();
        FORMATETC list = {(CLIPFORMAT)RegisterClipboardFormatW(CFSTR_SHELLIDLIST), nullptr, DVASPECT_CONTENT, -1, TYMED_HGLOBAL};
        fromExplorer = data->QueryGetData(&list) == S_OK;
        FORMATETC fmt = {CF_HDROP, nullptr, DVASPECT_CONTENT, -1, TYMED_HGLOBAL};
        STGMEDIUM stg = {};
        if (FAILED(data->GetData(&fmt, &stg))) return E_INVALIDARG;
        HDROP drop = (HDROP)GlobalLock(stg.hGlobal);
        if (drop) {
            UINT count = DragQueryFileW(drop, 0xFFFFFFFF, nullptr, 0);
            for (UINT i = 0; i < count; ++i) {
                std::wstring name(DragQueryFileW(drop, i, nullptr, 0) + 1, L'\0');
                DragQueryFileW(drop, i, &name[0], (UINT)name.size());
                name.resize(name.size() - 1);
                if (first.empty()) first = name;
                files += name + L"\n";
            }
            GlobalUnlock(stg.hGlobal);
        }
        ReleaseStgMedium(&stg);
        return files.empty() ? E_INVALIDARG : S_OK;
    }

    STDMETHODIMP QueryContextMenu(HMENU menu, UINT index, UINT firstId, UINT, UINT flags) override {
        if (flags & CMF_DEFAULTONLY) return MAKE_HRESULT(SEVERITY_SUCCESS, 0, 0);
        InsertMenuW(menu, index, MF_STRING | MF_BYPOSITION, firstId, L"Copiar con SuperCopier2");
        InsertMenuW(menu, index + 1, MF_STRING | MF_BYPOSITION, firstId + 1, L"Mover con SuperCopier2");
        // Con la captura activada, se vuelve la acción por defecto (como el original).
        if (GetFileAttributesW((DataDir() + L"\\capture.on").c_str()) != INVALID_FILE_ATTRIBUTES) {
            UINT def = GetMenuDefaultItem(menu, FALSE, 0);
            if (def == 1 && fromExplorer) SetMenuDefaultItem(menu, firstId, FALSE);
            else if (def == 2 && !SameVolume(first, dest)) SetMenuDefaultItem(menu, firstId + 1, FALSE);
        }
        return MAKE_HRESULT(SEVERITY_SUCCESS, 0, 2);
    }

    STDMETHODIMP InvokeCommand(LPCMINVOKECOMMANDINFO info) override {
        if (HIWORD(info->lpVerb) || LOWORD(info->lpVerb) > 1) return E_INVALIDARG;
        std::wstring text = dest + L"\n" + (LOWORD(info->lpVerb) == 1 ? L"1" : L"0") + L"\n" + files;
        int size = WideCharToMultiByte(CP_UTF8, 0, text.c_str(), (int)text.size(), nullptr, 0, nullptr, nullptr);
        std::string utf8(size, '\0');
        WideCharToMultiByte(CP_UTF8, 0, text.c_str(), (int)text.size(), &utf8[0], size, nullptr, nullptr);

        std::wstring dir = DataDir();
        CreateDirectoryW(dir.c_str(), nullptr);
        dir += L"\\inbox";
        CreateDirectoryW(dir.c_str(), nullptr);
        std::wstring name = dir + L"\\drop-" + std::to_wstring(GetTickCount64());
        std::wstring temp = name + L".tmp";
        HANDLE file = CreateFileW(temp.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, 0, nullptr);
        if (file == INVALID_HANDLE_VALUE) return E_FAIL;
        DWORD written = 0;
        BOOL ok = WriteFile(file, utf8.data(), (DWORD)utf8.size(), &written, nullptr);
        CloseHandle(file);
        if (!ok || !MoveFileW(temp.c_str(), (name + L".txt").c_str())) return E_FAIL;

        HANDLE app = OpenMutexW(SYNCHRONIZE, FALSE, L"SuperCopier2App");
        if (app) { CloseHandle(app); return S_OK; }
        wchar_t module[MAX_PATH] = L"";
        GetModuleFileNameW(g_module, module, MAX_PATH);
        std::wstring exe = module;
        exe = exe.substr(0, exe.find_last_of(L'\\') + 1) + L"supercopier2-gui.exe";
        return (INT_PTR)ShellExecuteW(nullptr, L"open", exe.c_str(), nullptr, nullptr, SW_SHOWNORMAL) > 32 ? S_OK : E_FAIL;
    }

    STDMETHODIMP GetCommandString(UINT_PTR, UINT, UINT*, CHAR*, UINT) override { return E_NOTIMPL; }
};

class Factory : public IClassFactory {
public:
    STDMETHODIMP QueryInterface(REFIID id, void** out) override {
        if (id != IID_IUnknown && id != IID_IClassFactory) { *out = nullptr; return E_NOINTERFACE; }
        *out = static_cast<IClassFactory*>(this);
        return S_OK;
    }
    STDMETHODIMP_(ULONG) AddRef() override { return 2; }
    STDMETHODIMP_(ULONG) Release() override { return 1; }
    STDMETHODIMP CreateInstance(IUnknown* outer, REFIID id, void** out) override {
        if (outer) return CLASS_E_NOAGGREGATION;
        DropExt* ext = new (std::nothrow) DropExt();
        if (!ext) return E_OUTOFMEMORY;
        HRESULT hr = ext->QueryInterface(id, out);
        ext->Release();
        return hr;
    }
    STDMETHODIMP LockServer(BOOL lock) override {
        if (lock) InterlockedIncrement(&g_refs); else InterlockedDecrement(&g_refs);
        return S_OK;
    }
};

static Factory g_factory;

STDAPI DllGetClassObject(REFCLSID clsid, REFIID id, void** out) {
    if (clsid != CLSID_SC2) return CLASS_E_CLASSNOTAVAILABLE;
    return g_factory.QueryInterface(id, out);
}

STDAPI DllCanUnloadNow() { return g_refs == 0 ? S_OK : S_FALSE; }

BOOL WINAPI DllMain(HINSTANCE module, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) g_module = module;
    return TRUE;
}
