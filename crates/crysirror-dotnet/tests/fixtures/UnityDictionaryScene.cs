// SPDX-License-Identifier: MPL-2.0
using System.Collections.Generic;
using UnityEngine;
namespace Fixtures {
    public sealed class DictionaryScene : MonoBehaviour {
        public Dictionary<int, int> Map = new Dictionary<int, int> {{1, 23}};
        public Dictionary<int, int>[] Maps = new Dictionary<int, int>[2];
        public int[][] Nested = new int[3][];
        public int Saved = -5;

        public enum Mode { None = 0 }
        public enum Bits : uint { All = 0xffffffff }
        public Mode SerializedMode;
        public Bits SerializedBits;
        public void Awake() { Bridge.Record(Map[1] + Saved + Maps.Length + Nested.Length + (int)SerializedMode + (SerializedBits == Bits.All ? 0 : -1)); }
    }
}
