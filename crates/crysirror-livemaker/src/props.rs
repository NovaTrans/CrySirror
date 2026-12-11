//! Component property ids. `id` holds pylivemaker's `PropertyType` numbers
//! (`PR_*`, 1-based with `PR_NONE` = 0); `p` holds the runtime's 0-based
//! property index, which is what component flag bits, `SetProp`/`GetProp`
//! and the creation routine 0x198A04 use (chart evidence: `GetProp(x, 5)`
//! is the width, `GetProp(x, 47)` the visibility).

macro_rules! props {
    ($($id:literal $name:ident;)*) => {
        #[allow(dead_code)]
        pub mod id { $(pub const $name: u8 = $id;)* }
        #[allow(dead_code)]
        pub mod p { $(pub const $name: u8 = ($id as u8).wrapping_sub(1);)* }
        pub fn name(id: u8) -> &'static str {
            match id { $($id => stringify!($name),)* _ => "UNKNOWN" }
        }
        /// Name of a 0-based runtime property index.
        pub fn name0(index: u8) -> &'static str {
            name(index.wrapping_add(1))
        }
        pub const COUNT: usize = [$($id),*].len();
    };
}

props! {
    0x00 NONE;
    0x01 NAME;
    0x02 PARENT;
    0x03 SOURCE;
    0x04 LEFT;
    0x05 TOP;
    0x06 WIDTH;
    0x07 HEIGHT;
    0x08 ZOOMX;
    0x09 COLOR;
    0x0A BORDERWIDTH;
    0x0B BORDERCOLOR;
    0x0C ALPHA;
    0x0D PRIORITY;
    0x0E OFFSETX;
    0x0F OFFSETY;
    0x10 FONTNAME;
    0x11 FONTHEIGHT;
    0x12 FONTSTYLE;
    0x13 LINESPACE;
    0x14 FONTCOLOR;
    0x15 FONTLINKCOLOR;
    0x16 FONTBORDERCOLOR;
    0x17 FONTHOVERCOLOR;
    0x18 FONTHOVERSTYLE;
    0x19 HOVERCOLOR;
    0x1A ANTIALIAS;
    0x1B DELAY;
    0x1C PAUSED;
    0x1D VOLUME;
    0x1E REPEAT;
    0x1F BALANCE;
    0x20 ANGLE;
    0x21 ONPLAYING;
    0x22 ONNOTIFY;
    0x23 ONMOUSEMOVE;
    0x24 ONMOUSEOUT;
    0x25 ONLBTNDOWN;
    0x26 ONLBTNUP;
    0x27 ONRBTNDOWN;
    0x28 ONRBTNUP;
    0x29 ONWHEELDOWN;
    0x2A ONWHEELUP;
    0x2B BRIGHTNESS;
    0x2C ONPLAYEND;
    0x2D INDEX;
    0x2E COUNT;
    0x2F ONLINK;
    0x30 VISIBLE;
    0x31 COLCOUNT;
    0x32 ROWCOUNT;
    0x33 TEXT;
    0x34 MARGINX;
    0x35 MARGINY;
    0x36 HALIGN;
    0x37 BORDERSOURCETL;
    0x38 BORDERSOURCETC;
    0x39 BORDERSOURCETR;
    0x3A BORDERSOURCECL;
    0x3B BORDERSOURCECC;
    0x3C BORDERSOURCECR;
    0x3D BORDERSOURCEBL;
    0x3E BORDERSOURCEBC;
    0x3F BORDERSOURCEBR;
    0x40 BORDERHALIGNT;
    0x41 BORDERHALIGNC;
    0x42 BORDERHALIGNB;
    0x43 BORDERVALIGNL;
    0x44 BORDERVALIGNC;
    0x45 BORDERVALIGNR;
    0x46 SCROLLSOURCE;
    0x47 CHECKSOURCE;
    0x48 AUTOSCRAP;
    0x49 ONSELECT;
    0x4A RCLICKSCRAP;
    0x4B ONOPENING;
    0x4C ONOPENED;
    0x4D ONCLOSING;
    0x4E ONCLOSED;
    0x4F CARETX;
    0x50 CARETY;
    0x51 IGNOREMOUSE;
    0x52 TEXTPAUSED;
    0x53 TEXTDELAY;
    0x54 HOVERSOURCE;
    0x55 PRESSEDSOURCE;
    0x56 GROUPINDEX;
    0x57 ALLOWALLUP;
    0x58 SELECTED;
    0x59 CAPTUREMASK;
    0x5A POWER;
    0x5B ORIGWIDTH;
    0x5C ORIGHEIGHT;
    0x5D APPEARX;
    0x5E APPEARY;
    0x5F PARTMOTION;
    0x60 PARAM;
    0x61 PARAM2;
    0x62 TOPINDEX;
    0x63 READONLY;
    0x64 CURSOR;
    0x65 POSZOOMED;
    0x66 ONPLAYSTART;
    0x67 PARAM3;
    0x68 ONMOUSEIN;
    0x69 ONMAPIN;
    0x6A ONMAPOUT;
    0x6B MAPSOURCE;
    0x6C AMP;
    0x6D WAVELEN;
    0x6E SCROLLX;
    0x6F SCROLLY;
    0x70 FLIPH;
    0x71 FLIPV;
    0x72 ONIDLE;
    0x73 DISTANCEX;
    0x74 DISTANCEY;
    0x75 CLIPLEFT;
    0x76 CLIPTOP;
    0x77 CLIPWIDTH;
    0x78 CLIPHEIGHT;
    0x79 DURATION;
    0x7A THUMBSOURCE;
    0x7B BUTTONSOURCE;
    0x7C MIN;
    0x7D MAX;
    0x7E VALUE;
    0x7F ORIENTATION;
    0x80 SMALLCHANGE;
    0x81 LARGECHANGE;
    0x82 MAPTEXT;
    0x83 GLYPHWIDTH;
    0x84 GLYPHHEIGHT;
    0x85 ZOOMY;
    0x86 CLICKEDSOURCE;
    0x87 ANIPAUSED;
    0x88 ONHOLD;
    0x89 ONRELEASE;
    0x8A REVERSE;
    0x8B PLAYING;
    0x8C REWINDONLOAD;
    0x8D COMPOTYPE;
    0x8E FONTSHADOWCOLOR;
    0x8F FONTBORDER;
    0x90 FONTSHADOW;
    0x91 ONKEYDOWN;
    0x92 ONKEYUP;
    0x93 ONKEYREPEAT;
    0x94 HANDLEKEY;
    0x95 ONFOCUSIN;
    0x96 ONFOCUSOUT;
    0x97 OVERLAY;
    0x98 TAG;
    0x99 CAPTURELINK;
    0x9A FONTHOVERBORDER;
    0x9B FONTHOVERBORDERCOLOR;
    0x9C FONTHOVERSHADOW;
    0x9D FONTHOVERSHADOWCOLOR;
    0x9E BARSIZE;
    0x9F MUTEONLOAD;
    0xA0 PLUSX;
    0xA1 PLUSY;
    0xA2 CARETHEIGHT;
    0xA3 REPEATPOS;
    0xA4 BLURSPAN;
    0xA5 BLURDELAY;
    0xA6 FONTCHANGEABLED;
    0xA7 IMEMODE;
    0xA8 FLOATANGLE;
    0xA9 FLOATZOOMX;
    0xAA FLOATZOOMY;
    0xAB CAPMASKLEVEL;
    0xAC PADDINGLEFT;
    0xAD PADDING_RIGHT;
}

// TComNew property setter order. LSB 117 streams store operands by numeric
// ID, but the native Execute at 0x198a04 iterates this permutation.
pub(crate) const LM3_INIT_ORDER:[u8;173]=[
0,1,2,168,7,169,132,100,5,6,3,4,8,157,171,172,9,10,11,12,13,14,159,160,15,16,17,18,19,20,21,22,23,24,153,154,155,156,25,26,165,27,28,29,162,30,167,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,57,58,59,60,61,62,63,64,65,66,67,68,69,70,71,72,73,74,75,76,77,78,79,161,80,81,82,83,84,85,86,87,88,170,89,90,91,92,93,94,95,96,97,98,166,99,101,102,103,104,105,106,107,108,109,110,111,112,113,114,115,116,117,118,119,120,121,122,123,124,125,126,127,128,129,130,131,133,134,135,136,137,138,139,140,141,142,143,144,145,146,147,148,149,150,151,152,158,163,164];
