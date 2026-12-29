// SPDX-License-Identifier: MPL-2.0
// Shared bounded SPU fixture interpreter. Entry points and ranges are caller supplied.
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
// Optional access trace of quadword loads and stores (fixture supplied).
#ifndef ND_SPU_LOAD
#define ND_SPU_LOAD(addr)
#endif
#ifndef ND_SPU_STORE
#define ND_SPU_STORE(addr)
#endif
static V& spu_ld(U v){ND_SPU_LOAD(v&0x3fff0);return mem(v);} static V& spu_st(U v){ND_SPU_STORE(v&0x3fff0);return mem(v);}
static U ix(U v,int sh,U x){v&=x;return (v<<sh)|(v>>((-sh)&31));}
// Optional exact SPU single precision (ND_SPU_EXTENDED_FLOAT): exponent 255
// is an ordinary range extension, denormals are zero, results truncate
// toward zero and saturate at the largest magnitude.
static double sd(U v){U e=(v>>23)&255;if(!e)return 0.0;double r=std::ldexp(1.0+double(v&0x7fffff)/8388608.0,int(e)-127);return (v>>31)?-r:r;}
static U ds(double d){if(d==0||std::isnan(d))return 0;U s=d<0?0x80000000u:0;d=std::fabs(d);int ex;double fr=std::frexp(d,&ex);int e=ex+126;
 if(e<=0)return s;if(e>255)return s|0x7fffffffu;return s|U(e)<<23|U((2*fr-1)*8388608.0);}
// SPU single precision has no infinities: overflow saturates to the largest magnitude.
static U SF(float z){return F(std::isinf(z)?std::copysign(3.4028235e38f,z):z);}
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
#ifdef ND_SPU_INTERCEPT
  if (ND_SPU_INTERCEPT()) continue;
#endif
  if(pc<ND_START||pc>=ND_END){fprintf(stderr,"unhandled pc %x after %d\n",pc,steps);exit(2);}
  int *ins=I[pc/4].data(),op=ins[0],a=ins[1],b=ins[2],c=ins[3],d=ins[4],next=pc+4;V &out=r[a&127];V B=r[b&127],C=r[c&127],D=r[d&127];Q val=0;
  auto by=[](V xx,int j){return (xx.w[j/4]>>(24-(j%4)*8))&255;};
  switch(op){
  case OP_cbd:{U off=(U(b)+C.w[0])&15;for(U j=0;j<16;j++)val=val<<8|(j==off?3:j+16);out=pack(val);break;}
  case OP_chd:{U off=(U(b)+C.w[0])&14;for(U j=0;j<16;j++)val=val<<8|(j>=off&&j<off+2?j-off+2:j+16);out=pack(val);break;}
  case OP_orx:out={{B.w[0]|B.w[1]|B.w[2]|B.w[3],0,0,0}};break;
  case OP_biz:if(!out.w[0])next=(B.w[0]&0xfffffffc)-0x4000;break;
  case OP_binz:if(out.w[0])next=(B.w[0]&0xfffffffc)-0x4000;break;
  case OP_hbrp: case OP_nop:case OP_lnop:case OP_hbr:case OP_hbrr:break;
  // Word-insertion shuffle mask and halfword branches (SPU ParticleSort).
  case OP_cwd:case OP_cwx:{U off=((op==OP_cwd?U(b):B.w[0])+C.w[0])&12;
    for(U j=0;j<16;j++)val=(val<<8)|(j>=off&&j<off+4?j-off:j+16);
    out=pack(val);break;}
  case OP_brhz:if(!(out.w[0]&65535))next=b;break;case OP_brhnz:if(out.w[0]&65535)next=b;break;
  case OP_bisl:next=(B.w[0]&0xfffffffc)-0x4000;out={{U(0x4000+pc+4),0,0,0}};break;
  case OP_cdd:{U off=(U(b)+C.w[0])&8;for(U j=0;j<16;j++)val=(val<<8)|(j>=off&&j<off+8?j-off:j+16);out=pack(val);break;}
  case OP_cntb:for(int j=0;j<16;j++)val=(val<<8)|__builtin_popcount(by(B,j));out=pack(val);break;
  case OP_gbb:for(int j=0;j<16;j++)val=val<<1|(by(B,j)&1);out={{U(val),0,0,0}};break;
  case OP_clgtbi:for(int j=0;j<16;j++)val=(val<<8)|(by(B,j)>U(c&255)?255:0);out=pack(val);break;
  case OP_rotqmby:{U n=((-C.w[0])&31)*8;out=pack(n>=128?0:q(B)>>n);}break;
  case OP_shlqby:{U n=(C.w[0]&31)*8;out=pack(n>=128?0:q(B)<<n);}break;
  case OP_brsl:out={{U(0x4000+pc+4),0,0,0}};next=b;break;
  case OP_stopd:fprintf(stderr,"original SPU assertion %x\n",pc);exit(2);
  case OP_lqa:out=spu_ld(b);break;case OP_stqa:spu_st(b)=out;break;
  case OP_hbra:break;
  // Word select mask from the preferred word's low four bits (bit 3 → word 0).
  case OP_fsm:{U bits=B.w[0]&15;for(int j=0;j<4;j++)out.w[j]=(bits>>(3-j))&1?~0u:0;break;}
  case OP_fsmbi:for(int i=0;i<16;i++)val=(val<<8)|((b&(1u<<(15-i)))?255u:0u);out=pack(val);break;
  case OP_shlqbyi:{int n=(c&31)*8;out=pack(n>=128?0:q(B)<<n);}break;case OP_rotqmbyi:{int n=((-c)&31)*8;out=pack(n>=128?0:q(B)>>n);}break;case OP_rotqmbii:out=pack(q(B)>>((-c)&7));break;
  case OP_lqr:out=spu_ld(0x4000+b);break;case OP_stqr:spu_st(0x4000+b)=out;break;
  case OP_lqd:out=spu_ld(C.w[0]+b);break;case OP_stqd:spu_st(C.w[0]+b)=out;break;
  case OP_lqx:out=spu_ld(B.w[0]+C.w[0]);break;case OP_stqx:spu_st(B.w[0]+C.w[0])=out;break;
  case OP_br:next=a;break;case OP_bi:next=(out.w[0]&0xfffffffc)-0x4000;break;case OP_brnz:if(out.w[0])next=b;break;case OP_brz:if(!out.w[0])next=b;break;
  case OP_ila:case OP_il:out=spl(b);break;case OP_ilhu:out=spl(U(b)<<16);break;
  case OP_shlqbii:out=pack(q(B)<<(c&7));break;
  case OP_rotqbii:{int n=c&7;Q Qb=q(B);out=pack(n?Qb<<n|Qb>>(128-n):Qb);}break;
  case OP_rotqbyi:case OP_rotqby:{int n=8*((op==OP_rotqby?C.w[0]:c)&15);Q Qb=q(B);out=pack(n?Qb<<n|Qb>>(128-n):Qb);}break;
  case OP_shufb:for(int i=0;i<16;i++){U j=by(D,i);U v=j&128?(j&0xc0)==0x80?0:(j&0xe0)==0xc0?255:128:by((j&16)?C:B,j&15);val=val<<8|v;}out=pack(val);break;
  case OP_gb:for(int j=0;j<4;j++)val=val<<1|(B.w[j]&1);out={{U(val),0,0,0}};break;
  case OP_sumb:for(int j=0;j<4;j++){U sb=0,sc=0;for(int k=j*4;k<j*4+4;k++){sb+=by(B,k);sc+=by(C,k);}out.w[j]=sc<<16|sb;}break;
  default:for(int j=0;j<4;j++){U x=B.w[j],y=C.w[j],z=D.w[j],v=0;float fx=f(x),fy=f(y),fz=f(z);
#ifdef ND_SPU_EXTENDED_FLOAT
   {double dx=sd(x),dy=sd(y),dz=sd(z);bool done=true;switch(op){
    case OP_fm:v=ds(dx*dy);break;case OP_fa:v=ds(dx+dy);break;case OP_fs:v=ds(dx-dy);break;
    case OP_fma:v=ds(dx*dy+dz);break;case OP_fnms:v=ds(dz-dx*dy);break;case OP_fms:v=ds(dx*dy-dz);break;
    case OP_fcgt:v=dx>dy?~0u:0;break;case OP_fcmgt:v=std::fabs(dx)>std::fabs(dy)?~0u:0;break;case OP_fceq:v=dx==dy?~0u:0;break;
    case OP_frest:v=dx!=0?ds(1.0/dx):(x&0x80000000u)|0x7fffffffu;break;
    case OP_frsqest:v=dx!=0?ds(1.0/std::sqrt(std::fabs(dx))):0x7fffffffu;break;
    case OP_fi:v=y;break;
    case OP_csflt:v=ds(std::ldexp(double(S(x)),-c));break;case OP_cuflt:v=ds(std::ldexp(double(x),-c));break;
    case OP_cflts:{double t=std::ldexp(dx,c);v=t<=-2147483648.?0x80000000u:t>=2147483647.?0x7fffffffu:U(S(t));}break;
    case OP_cfltu:{double t=std::ldexp(dx,c);v=t<=0?0:t>=4294967295.?0xffffffffu:U(t);}break;
    default:done=false;}
    if(done){out.w[j]=v;continue;}}
#endif
   switch(op){
   case OP_mpyhhu:v=(x>>16)*(y>>16);break;case OP_mpyui:v=(x&65535)*(c&65535);break;
   case OP_xshw:v=U(S(int16_t(x)));break;case OP_clgt:v=x>y?~0u:0;break;case OP_xorbi:v=x^((U(c)&255u)*0x01010101u);break;
   case OP_frsqest:v=F(fx!=0?1.f/std::sqrt(std::abs(fx)):0);break;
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
   case OP_roti:v=ix(x,c&31,~0u);break;
   // Halfword lanes: add, shift left, logical compare (10-bit immediates).
   case OP_ahi:v=(((x>>16)+U(c))&65535)<<16|((x+U(c))&65535);break;
   case OP_shlhi:{U n=U(c)&31;v=(n<16?((x>>16)<<n)&65535:0)<<16|(n<16?((x&65535)<<n)&65535:0);}break;
   case OP_clgthi:v=((x>>16)>(U(c)&65535)?0xffff0000u:0)|((x&65535)>(U(c)&65535)?0xffffu:0);break;
   case OP_fcmgt:v=std::fabs(fx)>std::fabs(fy)?~0u:0;break;
   case OP_csflt:v=F(float(std::ldexp(double(S(x)),-c)));break;
   case OP_clz:v=x?__builtin_clz(x):32;break;
   case OP_cflts:{double t=std::ldexp(double(fx),c);v=t<=-2147483648.?0x80000000u:t>=2147483647.?0x7fffffffu:U(S(t));}break;case OP_cuflt:v=F(std::ldexp(float(x),-c));break;case OP_cfltu:{double z=std::ldexp(double(fx),c);v=z<=0?0:z>=4294967295.?0xffffffffu:U(z);}break;
     case OP_ceq:v=x==y?~0u:0;break;case OP_sf:v=y-x;break;
     case OP_andbi:v=x&((U(c)&255u)*0x01010101u);break;
   case OP_orbi:v=x|((U(c)&255u)*0x01010101u);break;
     case OP_fm:v=SF(fx*fy);break;case OP_fa:v=SF(fx+fy);break;case OP_fs:v=SF(fx-fy);break;
   case OP_ceqhi:v=((x>>16)==(U(c)&65535)?0xffff0000:0)|((x&65535)==(U(c)&65535)?0xffff:0);break;
   case OP_fms:v=SF(std::fma(fx,fy,-fz));break;case OP_fceq:v=fx==fy?~0u:0;break;
  case OP_mpyu:v=(x&65535)*(y&65535);break;
  case OP_cg:v=U((x+y)<x);break;case OP_addx:v=x+y+(out.w[j]&1);break;
  case OP_rotmai:v=U(S(x)>>std::min(unsigned((-c)&63),31U));break;
  case OP_nor:v=~(x|y);break;case OP_nand:v=~(x&y);break;
  case OP_clgti:v=x>U(c)?~0u:0;break;case OP_fma:v=SF(std::fma(fx,fy,fz));break;case OP_fnms:v=SF(std::fma(-fx,fy,fz));break;case OP_fcgt:v=fx>fy?~0u:0;break;
   case OP_frest:v=F(fx!=0?1.f/fx:0);break;case OP_fi:v=y;break;
   default:fprintf(stderr,"opcode=%d pc=%x\n",op,pc);exit(2);
  }out.w[j]=v;}break;
  }
#ifdef ND_SPU_AFTER
  ND_SPU_AFTER(out);
#endif
  pc=next;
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
