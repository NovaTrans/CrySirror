// SPDX-License-Identifier: MPL-2.0
// Run real Upsample 0xB00 with two distinct source streams in an interior
// tile. Low stride 352 B, higher-resolution scene & result stride 1280 B.
#define ND_START 0xb00
#define ND_END 0x1998
#define ND_TILE_MAIN
#include "nd_spu_brightpass_fixture.cpp"
int main(int argc,char**argv){
 if(argc!=8&&argc!=9)return 2;
 init();FILE*h=fopen(argv[1],"rb");if(!h)return 2;unsigned char tmp[4];
 for(U a=0x4000;fread(tmp,1,4,h)==4;a+=4)mem(a).w[(a&15)>>2]=U(tmp[0])<<24|U(tmp[1])<<16|U(tmp[2])<<8|tmp[3];fclose(h);
 // Mixed lower/higher-res pixels are repeated; each stream remains independent.
 const U low=0xc000,scene=0x12000,dst=0x24000;
 for(U i=0;i<352*13;i+=8){U a=low+i;bool lit=argc==8 || ((i/352==5)&&(i/8%44==22));
    mem(a).w[(a>>2)&3]=lit?strtoul(argv[2],nullptr,16):0x068d068d;mem(a).w[((a>>2)&3)+1]=lit?strtoul(argv[3],nullptr,16):0x068d068d;}
 for(U i=0;i<1280*36;i+=8){U a=scene+i;mem(a).w[(a>>2)&3]=strtoul(argv[4],nullptr,16);mem(a).w[((a>>2)&3)+1]=strtoul(argv[5],nullptr,16);}
 r[0]=spl(0x4000+0xdead0);r[1]=spl(0x3f000);r[3]=spl(dst);r[4]=spl(low);r[5]=spl(scene);r[6]=spl(F(atof(argv[6])));run(0xb00);
 FILE*out=fopen(argv[7],"wb");if(!out)return 2;
 for(U a=dst;a<dst+160*36*8;a+=4){U v=mem(a).w[(a>>2)&3];unsigned char w[]={static_cast<unsigned char>(v>>24),static_cast<unsigned char>(v>>16),static_cast<unsigned char>(v>>8),static_cast<unsigned char>(v)};fwrite(w,4,1,out);}fclose(out);return 0;
}
