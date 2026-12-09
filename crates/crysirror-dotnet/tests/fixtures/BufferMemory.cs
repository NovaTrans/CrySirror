// SPDX-License-Identifier: MPL-2.0
using System;
using System.Runtime.InteropServices;

public static unsafe class BufferMemory
{
    // Deliberately larger than the runtime's 64 KiB copy window.
    const int Count = 70003;
    static byte Pattern(int i) => (byte)(i * 37 + i / 251);
    public static int Run() => Transfer(false);
    public static int InstalledRun() => Transfer(true);
    static int Transfer(bool forward)
    {
        byte[] input = new byte[Count+9], output = new byte[input.Length];
        for (int i=0; i<input.Length; ++i) input[i] = Pattern(i);
        IntPtr block = Marshal.AllocHGlobal(input.Length);
        try
        {
            byte* p = (byte*)block.ToPointer();
            Marshal.Copy(input,0,block,input.Length);
            Buffer.MemoryCopy(p+1,p+7,(long)Count,Count);
            Marshal.Copy(block,output,0,input.Length);
            for (int i=0;i<output.Length;i++)
                if(output[i]!=Pattern(i>=7 && i<7+Count ? (forward ? 1+(i-7)%6 : i-6) : i))return 1;
            Buffer.MemoryCopy(p+7,p+2,(ulong)Count,(ulong)Count);
            Marshal.Copy(block,output,0,input.Length);
            for(int i=0;i<Count;i++) if(output[2+i]!=Pattern(1+(forward ? i%6 : i)))return 2;
            Buffer.MemoryCopy(null,null,0L,0L);
            Buffer.MemoryCopy(p,p,(ulong)Count,(ulong)Count);
            try { Buffer.MemoryCopy(p,p+1,1L,2L); return 3; }
            catch(ArgumentOutOfRangeException e) { if(e.ParamName!="sourceBytesToCopy")return 4; }
            try { Buffer.MemoryCopy(p,p+1,1UL,ulong.MaxValue); return 5; }
            catch(ArgumentOutOfRangeException e) { if(e.ParamName!="sourceBytesToCopy")return 6; }
            return 0;
        }
        finally { Marshal.FreeHGlobal(block); }
    }
    public static int Pinned() => Pin(false);
    public static int InstalledPinned() => Pin(true);
    static int Pin(bool forward)
    {
        byte[] bytes={0,1,2,3,4,5};
        fixed(byte* p=bytes) Buffer.MemoryCopy(p+1,p+2,4L,3L);
        return bytes[1]==1 && bytes[2]==1 && bytes[3]==(forward?1:2) && bytes[4]==(forward?1:3) && bytes[5]==5 ? 0 : 7;
    }
    public static int Offsets()
    {
        byte[] data = { 7, 11, 23, 47, 95, 191 };
        fixed (byte* first = data)
        {
            byte* last = first + 5;
            if (last - first != 5 || first - last != -5) return 9;
            *(last - 2) = 81;
            if (data[3]!=81 || *(1 + first)!=11 || (last + (-4))!=first+1) return 10;
        }
        return 0;
    }
    public static int Main(){
        int run=Run(); if(run!=0)return run; int pin=Pinned(); return pin==0 ? Offsets() : pin;
    }
}
