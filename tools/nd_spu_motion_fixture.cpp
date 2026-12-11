// SPDX-License-Identifier: MPL-2.0
// Original MotionBlur tile pair on the two independent PPU job lists.
#define ND_START 0x340
#define ND_END 0x1cb8
#define ND_TILE_MAIN
#include "nd_spu_brightpass_fixture.cpp"
int main(int argc,char**argv){
 if(argc!=16)return 2;init();FILE*h=fopen(argv[1],"rb");if(!h)return 2;unsigned char b[4];
 for(U a=0x4000;fread(b,1,4,h)==4;a+=4)mem(a).w[(a&15)>>2]=U(b[0])<<24|U(b[1])<<16|U(b[2])<<8|b[3];fclose(h);
 const U W=64,H=20,scene=0x8000,aux=0x12000,scratch=0x1c000,compact=scratch+(W+32)*(H+32)*16,params=0x3c000,flag=0x3c100,out=0x8000;
 auto fill=[&](U s,const char*p,const char*q){for(U a=s;a<s+(W+32)*(H+32)*8;a+=8){
 mem(a).w[(a>>2)&3]=strtoul(p,nullptr,16);mem(a).w[((a>>2)&3)+1]=strtoul(q,nullptr,16);}};
 fill(scene,argv[2],argv[3]);fill(aux,argv[4],argv[5]);
 mem(params)={{H,W,128,40}};mem(params+16)={{F(640),F(360),F(16),F(atof(argv[14]))}};
 for(U i=0;i<4;i++){set(params+32+i*4,atof(argv[6+i]));set(params+64+i*4,atof(argv[10+i]));}
 // World/camera override and spotlight control off; this is a neutral fixture, not a scene snapshot.
 auto begin=[&](){r[0]=spl(0x4000+0xdead0);r[1]=spl(0x3f000);};begin();
 r[3]=spl(scene);r[4]=spl(aux);r[5]=spl(scratch);r[6]=spl(compact);r[7]=spl(params);r[8]=spl(flag);run(0x340);begin();
 r[3]=spl(scratch);r[4]=spl(compact);r[5]=spl(out);r[6]=spl(params);r[7]=spl(flag);run(0x14f0);
 FILE*dst=fopen(argv[15],"wb");if(!dst)return 2;
 for(U i=0;i<W*H*8;i+=4){U a=out+i,v=mem(a).w[(a>>2)&3];unsigned char z[]={static_cast<unsigned char>(v>>24),static_cast<unsigned char>(v>>16),static_cast<unsigned char>(v>>8),static_cast<unsigned char>(v)};fwrite(z,4,1,dst);}
 fclose(dst);return 0;
}