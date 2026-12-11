// SPDX-License-Identifier: MPL-2.0
// Narrow SPU interpreter for the original tiled BrightPass subroutine only.
// The generated instructions are temporary test data, never distributed.
#include <array>

#include <cstdint>
#include <cstring>
#include <cstdio>
#include <cstdlib>
#include <cmath>
#include <algorithm>
#include <vector>
using U=uint32_t; using S=int32_t; using Q=unsigned __int128;
struct V {U w[4]{};};
static V spl(U n){return {{n,n,n,n}};} static U F(float f){U o;memcpy(&o,&f,4);return o;} static float f(U v){float y;memcpy(&y,&v,4);return y;}
static Q q(V a){return Q(a.w[0])<<96|Q(a.w[1])<<64|Q(a.w[2])<<32|a.w[3];}
static V pack(Q x){return {{U(x>>96),U(x>>64),U(x>>32),U(x)}};}
static V m[16384],r[128]; static int pc;
static V& mem(U v){return m[(v&0x3fff0)>>4];} static void set(U v,float z){mem(v).w[(v&15)>>2]=F(z);}
static U ix(U v,int sh,U x){v&=x;return (v<<sh)|(v>>((-sh)&31));}
#ifndef ND_INSTRUCTIONS_LIMIT
#define ND_INSTRUCTIONS_LIMIT 0x9000
#endif
#ifndef ND_STOP
#define ND_STOP 0xdead0
#endif
static std::array<int,5> I[ND_INSTRUCTIONS_LIMIT/4];
#include "brightpass-local.inl"
#ifndef ND_START
#define ND_START 0x480
#define ND_END 0xd58
#endif
static void run(int st){
 pc=st;for(int steps=0;pc!=ND_STOP && ++steps<3000000;){
  if(pc<ND_START||pc>=ND_END){fprintf(stderr,"unhandled pc %x after %d\n",pc,steps);exit(2);}
  int *ins=I[pc/4].data(),op=ins[0],a=ins[1],b=ins[2],c=ins[3],d=ins[4],next=pc+4;V &out=r[a&127];V B=r[b&127],C=r[c&127],D=r[d&127];Q val=0;
  auto by=[](V xx,int j){return (xx.w[j/4]>>(24-(j%4)*8))&255;};
  switch(op){
  case OP_nop:case OP_lnop:case OP_hbr:case OP_hbrr:break;
  // Word-insertion shuffle mask and halfword branches (SPU ParticleSort).
  case OP_cwd:case OP_cwx:{U off=((op==OP_cwd?U(b):B.w[0])+C.w[0])&12;
    for(U j=0;j<16;j++)val=(val<<8)|(j>=off&&j<off+4?j-off:j+16);
    out=pack(val);break;}
  case OP_brhz:if(!(out.w[0]&65535))next=b;break;case OP_brhnz:if(out.w[0]&65535)next=b;break;
  case OP_brsl:out={{U(0x4000+pc+4),0,0,0}};next=b;break;
  case OP_stopd:fprintf(stderr,"original SPU assertion %x\n",pc);exit(2);
  case OP_lqa:out=mem(b);break;
  case OP_fsmbi:for(int i=0;i<16;i++)val=(val<<8)|((b&(1u<<(15-i)))?255u:0u);out=pack(val);break;
  case OP_shlqbyi:{int n=(c&31)*8;out=pack(n>=128?0:q(B)<<n);}break;case OP_rotqmbyi:{int n=((-c)&31)*8;out=pack(n>=128?0:q(B)>>n);}break;case OP_rotqmbii:out=pack(q(B)>>((-c)&7));break;
  case OP_lqr:out=mem(0x4000+b);break;case OP_stqr:mem(0x4000+b)=out;break;
  case OP_lqd:out=mem(C.w[0]+b);break;case OP_stqd:mem(C.w[0]+b)=out;break;
  case OP_lqx:out=mem(B.w[0]+C.w[0]);break;case OP_stqx:mem(B.w[0]+C.w[0])=out;break;
  case OP_br:next=a;break;case OP_bi:next=(out.w[0]&0xfffffffc)-0x4000;break;case OP_brnz:if(out.w[0])next=b;break;case OP_brz:if(!out.w[0])next=b;break;
  case OP_ila:case OP_il:out=spl(b);break;case OP_ilhu:out=spl(U(b)<<16);break;
  case OP_shlqbii:out=pack(q(B)<<(c&7));break;
  case OP_rotqbii:{int n=c&7;Q Qb=q(B);out=pack(n?Qb<<n|Qb>>(128-n):Qb);}break;
  case OP_rotqbyi:case OP_rotqby:{int n=8*((op==OP_rotqby?C.w[0]:c)&15);Q Qb=q(B);out=pack(n?Qb<<n|Qb>>(128-n):Qb);}break;
  case OP_shufb:for(int i=0;i<16;i++){U j=by(D,i);U v=j&128?(j&0xc0)==0x80?0:(j&0xe0)==0xc0?255:128:by((j&16)?C:B,j&15);val=val<<8|v;}out=pack(val);break;
  case OP_gb:for(int j=0;j<4;j++)val=val<<1|(B.w[j]&1);out={{U(val),0,0,0}};break;
  case OP_sumb:for(int j=0;j<4;j++){U sb=0,sc=0;for(int k=j*4;k<j*4+4;k++){sb+=by(B,k);sc+=by(C,k);}out.w[j]=sc<<16|sb;}break;
  default:for(int j=0;j<4;j++){U x=B.w[j],y=C.w[j],z=D.w[j],v=0;float fx=f(x),fy=f(y),fz=f(z);switch(op){
   case OP_xor:v=x^y;break;case OP_and:v=x&y;break;case OP_andc:v=x&~y;break;case OP_or:v=x|y;break;case OP_orc:v=x|~y;break;
   case OP_ori:v=x|U(c);break;case OP_ilh:v=U(b&65535)*0x10001u;break;
   case OP_andi:v=x&U(c);break;case OP_andhi:v=x&((U(c&65535)<<16)|(c&65535));break;case OP_iohl:v=out.w[j]|(b&65535);break;
   case OP_selb:v=(x&~z)|(y&z);break;case OP_ai:v=x+c;break;case OP_a:v=x+y;break;case OP_ah:v=((x+y)&65535)|((x&0xffff0000)+(y&0xffff0000));break;
   case OP_sfi:v=c-x;break;case OP_mpy:v=int16_t(x)*int16_t(y);break;case OP_mpyi:v=int16_t(x)*c;break;case OP_mpya:v=int16_t(x)*int16_t(y)+z;break;
   case OP_xsbh:v=(U(uint16_t(int16_t(int8_t(x>>16))))<<16)|U(uint16_t(int16_t(int8_t(x))));break;
   case OP_cgt:v=S(x)>S(y)?~0u:0;break;case OP_cgti:v=S(x)>c?~0u:0;break;case OP_ceqi:v=x==U(c)?~0u:0;break;
   case OP_ceqbi:v=0;for(int k=0;k<4;k++)if(((x>>(k*8))&255)==U(c&255))v|=255u<<(k*8);break;
   case OP_shli:v=(c&63)<32?x<<(c&31):0;break;case OP_shl:v=(y&63)<32?x<<(y&31):0;break;
   case OP_rotmi:v=((-c)&63)<32?x>>((-c)&31):0;break;case OP_rot:v=ix(x,y&31,~0u);break;
   case OP_clz:v=x?__builtin_clz(x):32;break;
   case OP_cflts:{double t=std::ldexp(double(fx),c);v=t<=-2147483648.?0x80000000u:t>=2147483647.?0x7fffffffu:U(S(t));}break;case OP_cuflt:v=F(std::ldexp(float(x),-c));break;case OP_cfltu:{double z=std::ldexp(double(fx),c);v=z<=0?0:z>=4294967295.?0xffffffffu:U(z);}break;
     case OP_ceq:v=x==y?~0u:0;break;case OP_sf:v=y-x;break;
     case OP_andbi:v=x&((U(c)&255u)*0x01010101u);break;
   case OP_orbi:v=x|((U(c)&255u)*0x01010101u);break;
     case OP_fm:v=F(fx*fy);break;case OP_fa:v=F(fx+fy);break;case OP_fs:v=F(fx-fy);break;
   case OP_fma:v=F(std::fma(fx,fy,fz));break;case OP_fnms:v=F(std::fma(-fx,fy,fz));break;case OP_fcgt:v=fx>fy?~0u:0;break;
   case OP_frest:v=F(fx!=0?1.f/fx:0);break;case OP_fi:v=y;break;
   default:fprintf(stderr,"opcode=%d pc=%x\n",op,pc);exit(2);
  }out.w[j]=v;}break;
  } pc=next;
 }
 if(pc!=ND_STOP){fprintf(stderr,"runaway %x\n",pc);exit(2);}
}

#ifndef ND_TILE_MAIN
int main(int argc,char**argv){
 if(argc!=12 && argc!=20)return 2;
 init();FILE*h=fopen(argv[1],"rb");if(!h)return 2; unsigned char tmp[4];for(U a=0x4000;fread(tmp,1,4,h)==4;a+=4)mem(a).w[(a&15)>>2]=U(tmp[0])<<24|U(tmp[1])<<16|U(tmp[2])<<8|tmp[3];fclose(h);
 U src=0x10000,dst1=0x20000,dst2=0x30000,params=0x3d000;
 for(int i=0;i<0xc000;i+=8){U a=src+i;const int tile=argc==20?12+2*((i/8%2)+2*(i/2048%2)):2;mem(a).w[(a>>2)&3]=strtoul(argv[tile],nullptr,16);mem(a).w[((a>>2)&3)+1]=strtoul(argv[tile+1],nullptr,16);}
 for(int k=0;k<8;k++)set(params+k*4,atof(argv[4+k]));
 r[0]=spl(0x4000+0xdead0);r[1]=spl(0x3f000);r[3]=spl(dst1);r[4]=spl(dst2);r[5]=spl(src);r[6]=spl(params);
 run(0x480);printf("returned mean=%08x (%g)",r[3].w[0],f(r[3].w[0]));for(U p:{dst1+0x800,dst2+0x800}){printf(" output %x:",p);for(int k=0;k<4;k++)printf(" %08x",mem(p).w[k]);}
 r[0]=spl(0x4000+0xdead0);r[1]=spl(0x3f000);r[3]=spl(0x38000);r[4]=spl(dst1);run(0xa80);
 printf(" output glow:");for(int k=0;k<2;k++)printf(" %08x",mem(0x38100).w[k]);puts("");
}

#endif
