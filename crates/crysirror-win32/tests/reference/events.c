/* SPDX-License-Identifier: MPL-2.0 */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <assert.h>
#include <stdio.h>

int main(void) {
    char name[64];
    snprintf(name,sizeof(name),"CrySirrorEvents-%lu",GetCurrentProcessId());
    HANDLE manual=CreateEventA(NULL,TRUE,FALSE,name);
    HANDLE again=CreateEventA(NULL,FALSE,TRUE,name);
    assert(manual && again && manual != again && GetLastError()==ERROR_ALREADY_EXISTS);
    HANDLE automatic=CreateEventA(NULL,FALSE,FALSE,NULL);
    HANDLE set[2]={again,automatic};
    assert(automatic && WaitForSingleObject(again,0)==WAIT_TIMEOUT);
    assert(SetEvent(manual) && CloseHandle(manual));
    assert(WaitForSingleObject(again,0)==WAIT_OBJECT_0 && WaitForSingleObject(again,0)==WAIT_OBJECT_0);
    assert(ResetEvent(again) && SetEvent(automatic));
    assert(WaitForMultipleObjects(2,set,TRUE,0)==WAIT_TIMEOUT);
    assert(WaitForMultipleObjects(2,set,FALSE,0)==WAIT_OBJECT_0+1);
    assert(WaitForSingleObject(automatic,0)==WAIT_TIMEOUT);
    assert(SetEvent(again) && SetEvent(automatic));
    assert(WaitForMultipleObjects(2,set,TRUE,0)==WAIT_OBJECT_0);
    assert(WaitForSingleObject(automatic,0)==WAIT_TIMEOUT);
    assert(PulseEvent(again) && WaitForSingleObject(again,4)==WAIT_TIMEOUT);
    assert(CloseHandle(again) && CloseHandle(automatic));
    return 0;
}
