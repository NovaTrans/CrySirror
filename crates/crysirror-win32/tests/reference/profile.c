/* SPDX-License-Identifier: MPL-2.0 */
/* Run only with an isolated user profile: GetProfile* targets win.ini. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <string.h>
#include <wchar.h>
#define TEST(x) do {if (!(x)) {fprintf(stderr,"failed line %u: %s, last=%lu\n",__LINE__,#x,GetLastError());return 1;}} while (0)
_Static_assert(sizeof(void*)==4,"32-bit guest ABI");
int main(void) {
    CHAR dir[MAX_PATH], path[MAX_PATH], out[48];
    WCHAR wpath[MAX_PATH], wout[48], section[80];
    TEST(GetTempPathA(MAX_PATH,dir) && GetTempFileNameA(dir,"crs",0,path));
    TEST(MultiByteToWideChar(CP_ACP,0,path,-1,wpath,MAX_PATH));
    TEST(WritePrivateProfileStringA("Video","Volume","0x2a",path));
    TEST(WritePrivateProfileStringA("Video","Title","'Hello'",path));
    TEST(GetPrivateProfileIntA("video","VOLUME",11,path)==42);
    TEST(GetPrivateProfileIntW(L"Video",L"Missing",68,wpath)==68);
    TEST(GetPrivateProfileStringW(L"video",L"title",NULL,wout,48,wpath)==5 && !wcscmp(wout,L"Hello"));
    memset(out,0x55,sizeof(out));
    TEST(GetPrivateProfileStringA("Video",NULL,NULL,out,48,path)==13 && !memcmp(out,"Volume\0Title\0",14));
    TEST(GetPrivateProfileStringA(NULL,NULL,NULL,out,48,path)==6 && !memcmp(out,"Video\0",7));
    TEST(GetPrivateProfileStringA("Video","Missing","Fallback   ",out,4,path)==3 && !memcmp(out,"Fal\0",4));
    TEST(WritePrivateProfileStringA("Video","Title",NULL,path));
    TEST(GetPrivateProfileStringA("Video","Title","gone",out,48,path)==4 && !strcmp(out,"gone"));
    TEST(WritePrivateProfileStringA("Video",NULL,NULL,path));
    TEST(!GetPrivateProfileStringA(NULL,NULL,NULL,out,48,path));
    TEST(!WritePrivateProfileStringA(NULL,NULL,NULL,path));
    TEST(DeleteFileA(path));
    swprintf(section,80,L"CrySirrorProfileProbe-%lu",GetCurrentProcessId());
    TEST(WriteProfileStringW(section,L"Count",L"-3"));
    TEST(GetProfileIntW(section,L"Count",0)==(UINT)-3);
    TEST(GetProfileStringW(section,L"Count",NULL,wout,48)==2 && !wcscmp(wout,L"-3"));
    TEST(WriteProfileStringW(section,NULL,NULL));
    TEST(GetProfileIntW(section,L"Count",57)==57);
    CHAR fname[64], mapping[MAX_PATH], dest[MAX_PATH], route[MAX_PATH+4], regbuf[16];
    HKEY rule, data;
    DWORD type, size = sizeof(regbuf);
    snprintf(fname,sizeof(fname),"crysirror-profile-%lu.ini",GetCurrentProcessId());
    snprintf(mapping,sizeof(mapping),"Software\\Microsoft\\Windows NT\\CurrentVersion\\IniFileMapping\\%s",fname);
    snprintf(dest,sizeof(dest),"Software\\CrySirror-ProfileProbe-%lu",GetCurrentProcessId());
    snprintf(route,sizeof(route),"USR:%s",dest);
    TEST(!RegCreateKeyA(HKEY_LOCAL_MACHINE,mapping,&rule));
    TEST(!RegSetValueExA(rule,"Named",0,REG_SZ,(BYTE*)route,(DWORD)strlen(route)+1));
    WritePrivateProfileStringA(NULL,NULL,NULL,fname);
    TEST(WritePrivateProfileStringA("Named","Period","123",fname));
    TEST(!RegOpenKeyExA(HKEY_CURRENT_USER,dest,0,KEY_READ|KEY_SET_VALUE,&data));
    TEST(!RegQueryValueExA(data,"Period",NULL,&type,(BYTE*)regbuf,&size));
    TEST(type==REG_SZ && size==4 && !strcmp(regbuf,"123"));
    TEST(!RegSetValueExA(data,"Period",0,REG_SZ,(const BYTE*)"14",3));
    TEST(GetPrivateProfileIntA("Named","Period",-1,fname)==14);
    TEST(WritePrivateProfileStringA("Named","Period",NULL,fname));
    TEST(RegQueryValueExA(data,"Period",NULL,&type,NULL,&size)==ERROR_FILE_NOT_FOUND);
    TEST(!RegCloseKey(data) && !RegCloseKey(rule));
    TEST(!RegDeleteKeyA(HKEY_CURRENT_USER,dest));
    TEST(!RegDeleteKeyA(HKEY_LOCAL_MACHINE,mapping));
    printf("eight profile exports and registry round trip passed, ACP=%u\n",GetACP());
    return 0;
}
