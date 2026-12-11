// SPDX-License-Identifier: MPL-2.0
// Native mode-2 field producer, between the mode test and item publication.
// Flags in all other bytes are carried from the previous cull branches.
#define ND_INSTRUCTIONS_LIMIT 0xe078
#define ND_START 0xe000
#define ND_END 0xe078
#define ND_STOP 0xdcd8
#define ND_TILE_MAIN
#include "nd_spu_brightpass_fixture.cpp"
int main(int argc,char**argv){
 if(argc!=4)return 2;init();FILE*h=fopen(argv[1],"rb");if(!h)return 2;
 unsigned char t[4];for(U a=0x4000;fread(t,1,4,h)==4;a+=4)mem(a).w[(a&15)>>2]=U(t[0])<<24|U(t[1])<<16|U(t[2])<<8|t[3];fclose(h);
 U ctx=0x21000,glob=0x22000,root=0x23000,desc=0x24000,item=0x25000;
 r[85]=spl(ctx);r[4]=spl(glob);r[7]=spl(2);r[80]=spl(item);
 mem(ctx+16).w[1]=desc;mem(glob+320).w[0]=root;
 mem(root).w[0]=0xaaaa0000u|strtoul(argv[2],nullptr,0);mem(desc+64).w[2]=0x35330000u|strtoul(argv[3],nullptr,0);
 r[5]=V{{0x5549abcd,0x12345678,0x1234ab89,0x9080ff01}};
 run(0xe000);for(U x:mem(item).w)printf("%08x",x);puts("");return 0;
}
