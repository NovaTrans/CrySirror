/* SPDX-License-Identifier: MPL-2.0 */
/* Independent ordinary-disk exercise for the 32-bit Windows file ABI. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <assert.h>
#include <string.h>
_Static_assert(sizeof(HFILE) == 4 && sizeof(HANDLE) == 4, "i686 only");

int main(void) {
    char directory[MAX_PATH], path[MAX_PATH], bytes[12] = "???????????";
    assert(GetTempPathA(MAX_PATH, directory));
    assert(GetTempFileNameA(directory, "cry", 0, path));
    HANDLE file = CreateFileA(path, GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                              NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    DWORD actual;
    assert(file != INVALID_HANDLE_VALUE && WriteFile(file, "abcdefghij", 10, &actual, NULL) && actual == 10);
    assert(CloseHandle(file));
    HFILE writer = _lopen(path, OF_READWRITE | OF_SHARE_DENY_NONE);
    HFILE reader = _lopen(path, OF_READ | OF_SHARE_DENY_NONE);
    assert(writer != HFILE_ERROR && reader != HFILE_ERROR);
    assert(_lopen(path, OF_READ | OF_SHARE_DENY_WRITE) == HFILE_ERROR && GetLastError() == ERROR_SHARING_VIOLATION);
    assert(GetFileType((HANDLE)(INT_PTR)reader) == FILE_TYPE_DISK);
    assert(_lread(reader, bytes, 4) == 4 && !memcmp(bytes, "abcd?", 5));
    assert(_llseek(reader, -1, FILE_CURRENT) == 3);
    assert(_hread(reader, bytes, 3) == 3 && !memcmp(bytes, "def", 3));
    assert(_llseek(writer, 5, FILE_BEGIN) == 5 && SetEndOfFile((HANDLE)(INT_PTR)writer));
    DWORD high = 123;
    assert(GetFileSize((HANDLE)(INT_PTR)reader, &high) == 5 && high == 0);
    assert(_hread(reader, bytes, 1) == 0);
    LONG high_offset = 1;
    assert(SetFilePointer((HANDLE)(INT_PTR)reader, 2, &high_offset, FILE_BEGIN) == 2 && high_offset == 1);
    high_offset = -1;
    assert(SetFilePointer((HANDLE)(INT_PTR)reader, -4, &high_offset, FILE_CURRENT) == 0xfffffffe && high_offset == 0);
    OVERLAPPED op = {0};
    op.Offset = 2;
    assert(WriteFile((HANDLE)(INT_PTR)writer, "XY", 2, &actual, &op) && actual == 2);
    assert(op.Internal == 0 && op.InternalHigh == 2 && op.Offset == 2);
    assert(SetFilePointer((HANDLE)(INT_PTR)writer, 0, NULL, FILE_CURRENT) == 4);
    assert(FlushFileBuffers((HANDLE)(INT_PTR)writer));
    assert(!FlushFileBuffers((HANDLE)(INT_PTR)reader) && GetLastError() == ERROR_ACCESS_DENIED);
    memset(bytes, '?', sizeof(bytes));
    op.Offset = 1;
    assert(ReadFile((HANDLE)(INT_PTR)reader, bytes, 3, NULL, &op));
    assert(op.InternalHigh == 3 && !memcmp(bytes, "bXY?", 4));
    op.Offset = 16;
    assert(!ReadFile((HANDLE)(INT_PTR)reader, bytes, 1, &actual, &op) && GetLastError() == ERROR_HANDLE_EOF && !actual);
    typedef struct { LONG status; ULONG_PTR information; } io_status;
    typedef LONG (WINAPI *nt_read)(HANDLE,HANDLE,void*,void*,io_status*,void*,ULONG,LARGE_INTEGER*,ULONG*);
    union { FARPROC raw; nt_read read; } nt;
    nt.raw = GetProcAddress(GetModuleHandleW(L"ntdll.dll"), "NtReadFile");
    assert(nt.raw);
    LARGE_INTEGER offset;
    offset.QuadPart = 1;
    io_status iosb = {0};
    SetLastError(2001);
    assert(!nt.read((HANDLE)(INT_PTR)reader,NULL,NULL,NULL,&iosb,bytes,3,&offset,NULL));
    assert(!iosb.status && iosb.information == 3 && !memcmp(bytes,"bXY",3));
    assert(GetLastError() == 2001);
    offset.QuadPart = 4096;
    assert((ULONG)nt.read((HANDLE)(INT_PTR)reader,NULL,NULL,NULL,&iosb,bytes,1,&offset,NULL)==0xc0000011);
    assert(GetLastError()==2001);
    assert(_lclose(reader) == 0 && _lclose(writer) == 0);
    WCHAR wide[MAX_PATH];
    assert(MultiByteToWideChar(CP_ACP, 0, path, -1, wide, MAX_PATH));
    file = CreateFileW(wide, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_ALWAYS, 0, NULL);
    assert(file != INVALID_HANDLE_VALUE && GetLastError() == ERROR_ALREADY_EXISTS);
    assert(CloseHandle(file));
    assert(CreateFileA(path, GENERIC_READ, 0, NULL, CREATE_NEW, 0, NULL) == INVALID_HANDLE_VALUE && GetLastError() == ERROR_FILE_EXISTS);
    assert(DeleteFileA(path));
    return 0;
}
