# SPDX-License-Identifier: MPL-2.0
# Works on the original MRI 1.8.1 and 1.9.2 and on the fixture-authoring Ruby.
class OrchardVisit
  attr_reader :position,:visits
end
File.open(ARGV.fetch(0),"rb") do |f|
  raise "slot header" unless Marshal.load(f)==:orchard
  visit=Marshal.load(f)
  raise "slot body" unless visit.is_a?(OrchardVisit) && visit.position==5 && visit.visits==1 && f.eof?
end
File.open(ARGV.fetch(1),"rb") do |f|
  ref=Marshal.load(f)
  raise "Marshal class/module identity" unless ref[5]==[String,Enumerable,String] && ref[5][0].equal?(ref[5][2])
  raise "Marshal graph" unless ref.equal?(ref[4]) && ref[3][:first].equal?(ref[3][:second]) && ref[2]==[-124,-123,-1,0,122,123,65536] && f.eof?
end
