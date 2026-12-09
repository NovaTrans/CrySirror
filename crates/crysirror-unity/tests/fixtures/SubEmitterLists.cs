// SPDX-License-Identifier: MPL-2.0
using UnityEngine;

public static class SubEmitterLists {
    public static int Arrange(ParticleSystem parent, ParticleSystem first, ParticleSystem second) {
        var s=parent.subEmitters;
        s.enabled=true;
        if(s.subEmittersCount!=0) return 1;
        s.AddSubEmitter(first, ParticleSystemSubEmitterType.Birth, ParticleSystemSubEmitterProperties.InheritColor);
        s.AddSubEmitter(second, ParticleSystemSubEmitterType.Collision, ParticleSystemSubEmitterProperties.InheritSize);
        if(s.subEmittersCount!=2 || s.GetSubEmitterSystem(0)!=first || s.GetSubEmitterSystem(1)!=second) return 2;
        if(s.GetSubEmitterType(1)!=ParticleSystemSubEmitterType.Collision ||
           s.GetSubEmitterProperties(0)!=ParticleSystemSubEmitterProperties.InheritColor) return 3;
        s.SetSubEmitterType(1, ParticleSystemSubEmitterType.Death);
        s.SetSubEmitterSystem(1, first);
        s.SetSubEmitterProperties(1, ParticleSystemSubEmitterProperties.InheritRotation);
        s.RemoveSubEmitter(0);
        if(s.subEmittersCount!=1 || s.GetSubEmitterSystem(0)!=first || s.GetSubEmitterType(0)!=ParticleSystemSubEmitterType.Death ||
           s.GetSubEmitterProperties(0)!=ParticleSystemSubEmitterProperties.InheritRotation) return 4;
        return 0;
    }
}
