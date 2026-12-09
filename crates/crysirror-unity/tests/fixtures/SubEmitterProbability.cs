// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
public static class SubEmitterProbability {
    public static int Set(ParticleSystem parent, ParticleSystem child) {
        var s=parent.subEmitters;
        if(s.GetSubEmitterEmitProbability(0)!=1f) return 1;
        s.SetSubEmitterEmitProbability(0,0.25f);
        s.AddSubEmitter(child,ParticleSystemSubEmitterType.Birth,ParticleSystemSubEmitterProperties.InheritNothing,0.75f);
        return s.GetSubEmitterEmitProbability(0)==0.25f && s.GetSubEmitterEmitProbability(1)==0.75f ? 0 : 2;
    }
}
