using System.Runtime.InteropServices;

public static class ParticlePhaseImports
{
    enum ParticleFlags : int { }
    [DllImport("LIBONI.DLL", EntryPoint = "MakePhase")]
    static extern int Pack(int group, ParticleFlags flags);
    [DllImport("libOni")]
    static extern int GetFlagsFromPhase(int phase);
    [DllImport("libOni")]
    static extern int GetGroupFromPhase(int phase);
    [DllImport("libOni", EntryPoint = "GetGroupFromPhase")]
    static extern int Wrong(long phase);
    [DllImport("unknown", EntryPoint = "GetGroupFromPhase")]
    static extern int Missing(int phase);
    [DllImport("libOni", EntryPoint = "getgroupfromphase")]
    static extern int WrongCase(int phase);
    public static int Validate() {
        int phase = Pack(unchecked((int)0xff012300), (ParticleFlags)unchecked((int)0xa0000005));
        return phase == unchecked((int)0xa0012305)
            && GetFlagsFromPhase(phase) == unchecked((int)0xa0000000)
            && GetGroupFromPhase(phase) == 0x012305 ? 1 : 0;
    }
    public static int WrongArgument() { return Wrong(1L); }
    public static int UnknownLibrary() { return Missing(1); }
    public static int WrongSymbol() { return WrongCase(1); }
}
