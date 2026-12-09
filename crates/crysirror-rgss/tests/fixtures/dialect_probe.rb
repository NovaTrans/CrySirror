# SPDX-License-Identifier: MPL-2.0
# Ruby 1.8 / 1.9 dialect probe projects for XP, VX and Ace. Expected values are written from
# MRI documentation; dialect_replay.py runs the player and compares.
require "fileutils"; require "zlib"
root=ARGV.fetch(0)
# [label, source, expected_inspect_for_18, expected_for_19]
P = [
 ["when-colon", "x=2; case x\nwhen 1: :a\nwhen 2: :b\nend", ":b", "SYNTAX"],
 ["str-index", "'abc'[0]", "97", "\"a\""],
 ["str-size-utf8", "'\xE3\x81\x82'.size", "3", "1"],
 ["hash-index", "{1=>2}.index(2)", "1", "1"],
 ["array-nitems", "[1,nil,2].nitems", "2", "NoMethodError"],
 ["obj-id", "o=Object.new; o.object_id.is_a?(Integer)", "true", "true"],
 ["str-each", "a=[]; \"x\\ny\".each{|l| a << l}; a.size", "2", "NoMethodError"],
 ["kcode", "$KCODE='u'; 1", "1", "1"],
 ["str-bytes", "'ab'.unpack('C*')", "[97, 98]", "[97, 98]"],
 ["sprintf", "sprintf('%03d|%-4s|%.2f|%x', 7, 'ab', 1.005, 255)", "\"007|ab  |1.00|ff\"", "\"007|ab  |1.00|ff\""],
 ["struct", "S=Struct.new(:a,:b); S.new(1,2).b", "2", "2"],
 ["comparable", "class V; include Comparable; attr_reader :v; def initialize(v);@v=v;end; def <=>(o);v<=>o.v;end;end; V.new(1)<V.new(2)", "true", "true"],
 ["sort_by", "[3,1,2].sort_by{|x|-x}", "[3, 2, 1]", "[3, 2, 1]"],
 ["inject", "(1..4).inject{|s,x|s+x}", "10", "10"],
 ["regexp-ja", "'\xE3\x81\x82\xE3\x81\x84' =~ /\xE3\x81\x84/", "3", "1"],
 ["gsub-hash-block", "'a1b2'.gsub(/\\d/){|m| (m.to_i*2).to_s}", "\"a2b4\"", "\"a2b4\""],
 ["define_method", "class DM; define_method(:z){42}; end; DM.new.z", "42", "42"],
 ["method_missing", "class MM; def method_missing(n,*a); n.to_s; end; end; MM.new.foo", "\"foo\"", "\"foo\""],
 ["ivar_get", "o=Object.new; o.instance_variable_set(:@q,5); o.instance_variable_get(:@q)", "5", "5"],
 ["alias_method", "class AM; def a;1;end; alias_method :b,:a; end; AM.new.b", "1", "1"],
 ["rand-range", "srand(1); r=rand(10); r>=0 && r<10", "true", "true"],
 ["integer-chr", "65.chr", "\"A\"", "\"A\""],
 ["float-round", "2.5.round", "3", "3"],
 ["int-div-neg", "-7/2", "-4", "-4"],
 ["string-mul-format", "'%s-%s' % ['a','b']", "\"a-b\"", "\"a-b\""],
 ["time-now", "Time.now.is_a?(Time)", "true", "true"],
 ["objectspace", "ObjectSpace.respond_to?(:each_object)", "true", "true"],
 ["zlib-inflate", "Zlib::Inflate.inflate(Zlib::Deflate.deflate('hi'))", "\"hi\"", "\"hi\""],
 ["win32api-const", "defined?(Win32API) ? 'yes' : 'no'", "\"yes\"", "\"yes\""],
 ["catch-throw", "catch(:t){ throw :t, 9 }", "9", "9"],
 ["retry-rescue", "n=0; begin; n+=1; raise 'x' if n<3; rescue; retry; end; n", "3", "3"],
 ["block-local-1.8", "x=1; [5].each{|x|}; x", "5", "1"],
 ["string-succ", "'az'.succ", "\"ba\"", "\"ba\""],
 ["array-pack-str", "[1,2].pack('v*').unpack('v*')", "[1, 2]", "[1, 2]"],
 ["symbol-to_proc", "[1,2].map(&:to_s)", "[\"1\", \"2\"]", "[\"1\", \"2\"]"],
 ["force_encoding", "'a'.respond_to?(:force_encoding)", "false", "true"],
 ["encode-sjis", "\"\xE3\x81\x82\".encode('Shift_JIS').bytesize", "NoMethodError", "2"],
 ["hash-order", "h={}; h[:z]=1; h[:a]=2; h.keys", "ANY", "[:z, :a]"],
 ["lambda-arity", "lambda{|a,b|}.arity", "2", "2"],
 ["proc-new-return", "def pr; Proc.new{ return 4 }.call; 5; end; pr", "4", "4"],
 ["dir-glob", "Dir.respond_to?(:glob)", "true", "true"],
 ["file-exist", "FileTest.respond_to?(:exist?)", "true", "true"],
 ["kernel-load_data", "respond_to?(:load_data, true)", "true", "true"],
 ["float-to_s", "(0.1+0.2).to_s", "\"0.3\"", "\"0.30000000000000004\""],
 ["bignum", "(2**70).to_s", "\"1180591620717411303424\"", "\"1180591620717411303424\""],
 ["string-scan", "'a1b22'.scan(/\\d+/)", "[\"1\", \"22\"]", "[\"1\", \"22\"]"],
 ["gsub-backref", "'ab'.gsub(/(a)/, '<\\\\1>')", "\"<a>b\"", "\"<a>b\""],
 ["rescue-modifier", "(raise 'x' rescue 7)", "7", "7"],
 ["ensure", "a=[]; begin; a<<1; ensure; a<<2; end; a", "[1, 2]", "[1, 2]"],
 ["super-implicit", "class SA; def f(x);x;end;end; class SB<SA; def f(x);super;end;end; SB.new.f(3)", "3", "3"],
 ["const-lookup", "module MA; K=1; class C; def k;K;end;end;end; MA::C.new.k", "1", "1"],
 ["string-tr", "'hello'.tr('el','ip')", "\"hippo\"", "\"hippo\""],
 ["each_with_index", "r=[];%w(a b).each_with_index{|s,i|r<<i};r", "[0, 1]", "[0, 1]"],
 ["while-modifier-begin", "i=0; begin; i+=1; end while false; i", "1", "1"],
 ["flip-flop", "(1..10).select{|i| true if (i==3)..(i==5) }", "[3, 4, 5]", "[3, 4, 5]"],
 ["string-unpack-U", "[0x3042].pack('U').unpack('C*')", "[227, 129, 130]", "[227, 129, 130]"],
 ["marshal-roundtrip", "Marshal.load(Marshal.dump([1,'a',{:b=>2.5}]))", "[1, \"a\", {:b=>2.5}]", "[1, \"a\", {:b=>2.5}]"],
 ["object-clone-frozen", "s='a'.freeze; s.clone.frozen?", "true", "true"],
 ["dup-ivars", "o=Object.new; o.instance_variable_set(:@a,[1]); o.dup.instance_variable_get(:@a).equal?(o.instance_variable_get(:@a))", "true", "true"],
 ["method-obj", "1.method(:+).call(2)", "3", "3"],
 ["send-private", "class SP; private; def h;8;end;end; SP.new.send(:h)", "8", "8"],
 ["instance_eval", "Object.new.instance_eval{ 6 }", "6", "6"],
 ["class_eval-str", "class CE;end; CE.class_eval('def g; 2; end'); CE.new.g", "2", "2"],
 ["numeric-step", "a=[]; 1.step(5,2){|i|a<<i}; a", "[1, 3, 5]", "[1, 3, 5]"],
 ["string-center", "'ab'.center(6,'*')", "\"**ab**\"", "\"**ab**\""],
 ["array-flatten-compact", "[[1,[nil,2]]].flatten.compact", "[1, 2]", "[1, 2]"],
 ["hash-default-proc", "h=Hash.new{|hh,k|hh[k]=k*2}; h[3]", "6", "6"],
 ["math", "Math.sqrt(16).to_i", "4", "4"],
 ["case-range", "case 5 when 1..3 then :a when 4..6 then :b end", ":b", ":b"],
 ["string-casecmp", "'A'.casecmp('a')", "0", "0"],
 ["eval-binding", "def bb; z=3; binding; end; eval('z', bb)", "3", "3"],
 ["__FILE__", "__FILE__.is_a?(String)", "true", "true"],
 ["global-$!", "begin; raise 'q'; rescue; $!.message; end", "\"q\"", "\"q\""],
 ["exception-backtrace", "begin; raise 'q'; rescue => e; e.backtrace.is_a?(Array); end", "true", "true"],
 ["object-to_a-1.8", "1.to_a", "[1]", "NoMethodError"],
 ["string-each_char", "'ab'.respond_to?(:each_char)", "ANY", "true"],
 ["fiber", "f=Fiber.new{Fiber.yield 1; 2}; [f.resume,f.resume]", "NameError", "[1, 2]"],
]
[["XP","rxdata","RGSS104E.dll",1],["VX","rvdata","RGSS202E.dll",2],["Ace","rvdata2","System\\RGSS301.dll",3]].each do |name,ext,dll,v|
  dir=File.join(root,name); data=File.join(dir,"Data"); FileUtils.mkdir_p(data)
  File.binwrite(File.join(dir,"Game.ini"),"[Game]\r\nLibrary=#{dll}\r\nScripts=Data\\Scripts.#{ext}\r\nTitle=Probe\r\n")
  body = +"$out=[]\n"
  P.each do |label,src,_,_|
    body << "begin\n  $out << [#{label.dump}, eval(#{src.b.dump}).inspect]\nrescue ScriptError, StandardError => e\n  $out << [#{label.dump}, 'ERR ' + e.class.to_s + ': ' + e.message.to_s[0,80]]\nend\n"
  end
  body << "File.open('probe.txt','wb'){|f| $out.each{|l,r| f.write(l + \"\\t\" + r + \"\\n\")}}\nloop { Graphics.update }\n"
  File.binwrite(File.join(data,"Scripts.#{ext}"),Marshal.dump([[1,"Probe".b,Zlib.deflate(body.b)]]))
end
File.binwrite(File.join(root,"expected.tsv"), P.map{|l,_,a,b| [l,a,b].join("\t")}.join("\n"))
