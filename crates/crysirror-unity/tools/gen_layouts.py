#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Generate built-in class layouts for Unity players built without type trees.

Input: per-version editor type-tree dumps (InfoJson format of the
TypeTreeDumper tool) kept outside the repository, e.g.
local/reference/unity-typetree-dumps/<version>.json. Output: one compact
layout file per version, `<level>\t<type>\t<name>\t<size>\t<flags>` per
node in preorder, each class introduced by `#<class id>\t<name>`.
The player admits a layout only after it decodes the player's own objects.

usage: gen_layouts.py <dump dir> <out dir> <version>... -- <class id>...
"""
import json, os, sys

def main():
    args = sys.argv[1:]
    sep = args.index('--')
    dump_dir, out_dir, versions = args[0], args[1], args[2:sep]
    wanted = {int(c) for c in args[sep + 1:]}
    for version in versions:
        data = json.load(open(os.path.join(dump_dir, version + '.json')))
        lines = []
        for c in sorted(data['Classes'], key=lambda c: c['TypeID']):
            if c['TypeID'] not in wanted or not c.get('ReleaseRootNode'):
                continue
            lines.append(f"#{c['TypeID']}\t{c['Name']}")
            def walk(n, level):
                lines.append(f"{level}\t{n['TypeName']}\t{n['Name']}\t{n['ByteSize']}\t{n['MetaFlag']}")
                for ch in n.get('SubNodes', []):
                    walk(ch, level + 1)
            walk(c['ReleaseRootNode'], 0)
        with open(os.path.join(out_dir, version + '.txt'), 'w') as f:
            f.write('\n'.join(lines) + '\n')

if __name__ == '__main__':
    main()
