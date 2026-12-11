// SPDX-License-Identifier: MPL-2.0
// Execute shipped final-post tile preparation with independent 5/8 DMA streams.
// No proprietary instructions or textures are embedded in this executable.
#define ND_START 0x6f0
#define ND_END 0x7448
#define ND_TILE_MAIN
#include "nd_spu_brightpass_fixture.cpp"
int main(int argc,char**argv){
 if(argc!=7&&argc!=8)return 2;init();FILE*h=fopen(argv[1],"rb");if(!h)return 2;unsigned char b[4];
 for(U a=0x4000;fread(b,1,4,h)==4;a+=4)mem(a).w[(a&15)>>2]=U(b[0])<<24|U(b[1])<<16|U(b[2])<<8|b[3];fclose(h);
 const U W=64,H=20,half=0xc400,full=0xf000,dst=0x18000,unpacked=0x29000,params=0x3a000,flag=0x3b000;
 auto fill=[&](U start,U size,const char*p,const char*q){for(U a=start;a<start+size;a+=8){
  mem(a).w[(a>>2)&3]=strtoul(p,nullptr,16);mem(a).w[((a>>2)&3)+1]=strtoul(q,nullptr,16);}};
 fill(half,512*20,argv[2],argv[3]);fill(full,768*36,argv[4],argv[5]);
 if(argc==8) {
  fill(half,512*20,"00000000","00000000");
  const U a=half+10*512+32*8;mem(a).w[(a>>2)&3]=strtoul(argv[2],nullptr,16);
  mem(a).w[((a>>2)&3)+1]=strtoul(argv[3],nullptr,16);
 }
 mem(params)={{H,W,0,0}};mem(params+96)={{F(128),F(40),F(1280),F(720)}};
 auto begin=[&](){r[0]=spl(0x4000+0xdead0);r[1]=spl(0x3f000);};begin();
 r[3]=spl(half);r[4]=spl(unpacked);r[5]=spl(params);run(0x6b40);
 begin();r[3]=spl(full+64);r[4]=spl(dst);r[5]=spl(unpacked);r[6]=spl(params);r[7]=spl(flag);run(0x6f0);
 FILE*out=fopen(argv[6],"wb");if(!out)return 2;
 for(U y=0;y<H;y++)for(U x=0;x<W;x++)for(U ch=0;ch<6;ch++){
  U s=dst+((y+8)*(W+16)+((x+8)&~3))*24+ch*16+((x+8)&3)*4,v=mem(s).w[(s>>2)&3];
  unsigned char z[]={static_cast<unsigned char>(v>>24),static_cast<unsigned char>(v>>16),static_cast<unsigned char>(v>>8),static_cast<unsigned char>(v)};fwrite(z,4,1,out);
 }fclose(out);return 0;
}
