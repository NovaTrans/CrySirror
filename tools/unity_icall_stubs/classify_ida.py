import idaapi, idautils, idc, ida_auto, ida_funcs, ida_ua
ida_auto.auto_wait()
want=set(l.strip() for l in open(idc.ARGV[2]))
out=open(idc.ARGV[1],'w')
def resolve(ea, depth=0):
    # follow thunks / single jmp
    if depth>4: return ea
    m=idc.print_insn_mnem(ea)
    if m=="jmp":
        t=idc.get_operand_value(ea,0)
        if ida_funcs.get_func(t) and ida_funcs.get_func(t).start_ea==t: return resolve(t, depth+1)
    return ea
def classify(ea):
    ea=resolve(ea)
    f=ida_funcs.get_func(ea)
    if not f: return ("nofunc","")
    items=list(idautils.FuncItems(f.start_ea))
    if len(items)>4: return ("complex",str(len(items)))
    ins=[(idc.print_insn_mnem(h), idc.print_operand(h,0), idc.print_operand(h,1), idc.get_operand_value(h,1), idc.get_operand_type(h,1)) for h in items]
    if ins[-1][0]!="retn": return ("complex","noret")
    body=ins[:-1]
    if not body: return ("void","")
    if len(body)==1:
        m,a,b,v,t=body[0]
        if m=="xor" and a==b and a in("eax","rax","al","ecx"): return ("zero","")
        if m=="xorps" and a=="xmm0": return ("fzero","")
        if m=="mov" and a in("eax","rax","al") and t==ida_ua.o_imm: return ("imm",str(v if v<2**63 else v-2**64))
        if m=="or" and a in("eax","rax") and t==ida_ua.o_imm: return ("imm","-1")
        if m=="movss" and a=="xmm0" and t==ida_ua.o_mem: 
            import struct
            return ("float", repr(struct.unpack('<f', idc.get_bytes(v,4))[0]) if v else "?")
        if m=="movsd" and a=="xmm0" and t==ida_ua.o_mem:
            import struct
            return ("double", repr(struct.unpack('<d', idc.get_bytes(v,8))[0]) if v else "?")
    return ("complex", ";".join("%s %s,%s"%(m,a,b) for m,a,b,v,t in body))
found={}
import ida_bytes
def isname(ea):
    p=ida_bytes.get_qword(ea)
    s=idc.get_strlit_contents(p)
    return s is not None and b"::" in s
present=set()
for s in idautils.Strings():
    t=str(s)
    if t not in want: continue
    present.add(t)
    for x in idautils.XrefsTo(s.ea):
        if idc.get_segm_name(x.frm) in (".data", ".rdata") and ida_bytes.get_qword(x.frm)==s.ea:
            # name array (null-terminated) followed by the function array
            a=x.frm
            while isname(a-8): a-=8
            b=x.frm
            while isname(b): b+=8
            if ida_bytes.get_qword(b)!=0: continue
            n=(b-a)//8
            fn=ida_bytes.get_qword(a+(n+1)*8+(x.frm-a))
            if ida_funcs.get_func(fn): found[t]=fn
            continue
        h=idc.prev_head(x.frm)
        if idc.print_insn_mnem(h)=="lea" and idc.print_operand(h,0)=="rdx":
            found[t]=idc.get_operand_value(h,1)
for t in sorted(want):
    if t not in found:
        out.write("%s\t%s\t\n"%(t, "unmatched" if t in present else "absent")); continue
    k,v=classify(found[t])
    out.write("%s\t%s\t%s\t%x\n"%(t,k,v,found[t]))
out.close(); idc.qexit(0)
