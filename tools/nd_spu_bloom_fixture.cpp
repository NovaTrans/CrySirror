// SPDX-License-Identifier: MPL-2.0
// Numeric isolated Bloom job; the SPU code itself is supplied from the disc.
// 0x781398 prepares 106 DMA entries of 1408 bytes including 8-pixel
// halos. 0x38FC..0x393C calls the six stages and writes from workspace+1024.
#define ND_START 0xec0
#define ND_END 0x3490
#define ND_TILE_MAIN
#include "nd_spu_brightpass_fixture.cpp"
int main(int argc,char**argv){
 if(argc!=16)return 2;
 init();FILE*h=fopen(argv[1],"rb");if(!h)return 2;unsigned char tmp[4];
 for(U a=0x4000;fread(tmp,1,4,h)==4;a+=4)mem(a).w[(a&15)>>2]=U(tmp[0])<<24|U(tmp[1])<<16|U(tmp[2])<<8|tmp[3];fclose(h);
 U base=0x10000,params=0x3d000;for(int j=0;j<9;j++)set(params+j*4,atof(argv[j+2]));
 for(int j=0;j<3;j++)set(params+48+j*4,atof(argv[j+11]));
 FILE*in=fopen(argv[14],"rb");if(!in)return 2; // 160x90 logical half RGBA, raw big-endian.
 for(U y=0;y<90;y++)for(U x=0;x<160;x++)for(U k=0;k<2;k++){
  U a=base+(y+8)*1408+(x+8)*8+k*4;if(fread(tmp,1,4,in)!=4)return 3;
  mem(a).w[(a&15)>>2]=U(tmp[0])<<24|U(tmp[1])<<16|U(tmp[2])<<8|tmp[3];
 }fclose(in);
 for(int st:{0x2de0,0x3000,0xec0,0x3200,0x33c0,0x2480}){
  U addr=base+(st==0x2de0||st==0x3000||st==0xec0?11264:1024);
  r[0]=spl(0x4000+0xdead0);r[1]=spl(0x3f000);r[3]=spl(addr);r[4]=spl(addr);r[5]=spl(params);run(st);
 }
 FILE*out=fopen(argv[15],"wb");if(!out)return 2;
 for(U a=base+1024;a<base+1024+90*160*8;a+=4){U v=mem(a).w[(a&15)>>2];unsigned char w[]={static_cast<unsigned char>(v>>24),static_cast<unsigned char>(v>>16),static_cast<unsigned char>(v>>8),static_cast<unsigned char>(v)};fwrite(w,4,1,out);}fclose(out);return 0;
}
