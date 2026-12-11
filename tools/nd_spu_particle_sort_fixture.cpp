// SPDX-License-Identifier: MPL-2.0
// Bounded replay of BCAS20097 ParticleSort's five/seven digit radix chain.
// Read 16-byte native sort records (not billboards) from a controlled input;
// retain the whole permutation, not only which threshold a particle crossed.
#define ND_START 0x2170
#define ND_END 0x2834
#define ND_TILE_MAIN
#include "nd_spu_brightpass_fixture.cpp"
static U readbe(const unsigned char*t){return U(t[0])<<24|U(t[1])<<16|U(t[2])<<8|t[3];}
int main(int argc,char**argv){
 if(argc!=5)return 2;init();FILE*h=fopen(argv[1],"rb");if(!h)return 2;
 unsigned char raw[16];for(U a=0x4000;fread(raw,1,4,h)==4;a+=4)mem(a).w[(a&15)>>2]=readbe(raw);fclose(h);
 // 2AA0 reads GlobalParams+336, compares to 2, and stores that result in
 // the first byte of LS 0x7BD0; 27AC/27BC/27C4 consume that byte.
 mem(0x4000+0x3bd0).w[0]=atoi(argv[2])==2?0x01000000u:0u;
 U src=0x10000,dst=0x18000,count=0;h=fopen(argv[3],"rb");if(!h)return 2;
 while(fread(raw,1,16,h)==16){if(count>=1024)return 2;for(U j=0;j<4;j++)mem(src+16*count).w[j]=readbe(raw+4*j);count++;}fclose(h);
 r[0]=spl(0x4000+0xdead0);r[1]=spl(0x3f000);r[3]=spl(src);r[4]=spl(dst);r[5]=spl(count);run(0x26e8);
 h=fopen(argv[4],"wb");if(!h)return 2;for(U k=0;k<count;k++)for(U j=0;j<4;j++){U x=mem(dst+16*k).w[j];unsigned char w[]={static_cast<unsigned char>(x>>24),static_cast<unsigned char>(x>>16),static_cast<unsigned char>(x>>8),static_cast<unsigned char>(x)};fwrite(w,4,1,h);}fclose(h);return 0;
}
