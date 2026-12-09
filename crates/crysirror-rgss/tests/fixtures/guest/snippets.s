# SPDX-License-Identifier: MPL-2.0
# Guest x86 snippets for win32_guest_probe.rb (assembled by build.sh).
.intel_syntax noprefix
.text
# add: CallWindowProc(code, hwnd, msg, wparam, lparam) -> msg + wparam
.globl add
add:
    mov eax, [esp+8]
    add eax, [esp+12]
    ret 16
# poke: writes 0x12345678 to the buffer passed as hwnd
.globl poke
poke:
    mov eax, [esp+4]
    mov dword ptr [eax], 0x12345678
    mov eax, 1
    ret 16
# callimport: calls the function pointer passed in wparam, returns its EAX
.globl callimport
callimport:
    mov eax, [esp+12]
    call eax
    ret 16
# counter: callback(any) increments the dword at [counter cell] (patched) and returns 1
.globl counter
counter:
    mov eax, 0x11111111
    inc dword ptr [eax]
    mov eax, 1
    ret 4
# wndproc(hwnd,msg,w,l): WM_USER+1 -> 42, otherwise DefWindowProcA (patched address)
.globl wndproc
wndproc:
    cmp dword ptr [esp+8], 0x401
    jne 1f
    mov eax, 42
    ret 16
1:  mov eax, 0x22222222
    jmp eax
# seh: install a frame handler, fault, and return the value the handler set
.globl seh
seh:
    push 0x33333333
    push dword ptr fs:[0]
    mov dword ptr fs:[0], esp
    xor eax, eax
    mov eax, [eax]
    nop
    nop
    pop dword ptr fs:[0]
    add esp, 4
    ret 16
# handler(record, frame, context, dispatcher): Eax=55, Eip+=2, continue
.globl handler
handler:
    mov eax, [esp+12]
    add dword ptr [eax+0xb8], 2
    mov dword ptr [eax+0xb0], 55
    xor eax, eax
    ret
# thread(param): stores param*2 at [param], returns 7
.globl thread
thread:
    mov eax, [esp+4]
    mov ecx, eax
    add ecx, ecx
    mov [eax], ecx
    mov eax, 7
    ret 4
# fsqrt: x87 through an import (sqrt address in wparam), result*1000 as integer
.globl fsqrt
fsqrt:
    sub esp, 8
    mov dword ptr [esp], 0
    mov dword ptr [esp+4], 0x40390000
    mov eax, [esp+20]
    call eax
    add esp, 8
    sub esp, 4
    push 1000
    fimul dword ptr [esp]
    fistp dword ptr [esp+4]
    pop eax
    pop eax
    ret 16
