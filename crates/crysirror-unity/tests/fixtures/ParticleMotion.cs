// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
public static class ParticleMotion {
    public static ParticleSystem Create() {return new GameObject().AddComponent<ParticleSystem>();}
    public static int Configure(ParticleSystem ps) {
        var main = ps.main;
        main.startLifetime = 1;
        main.startSize = new ParticleSystem.MinMaxCurve(2f, 6f);
        var size = ps.sizeOverLifetime;
        size.enabled = true;
        size.separateAxes = true;
        size.x = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0,0,1,1));
        size.y = 0.5f;
        if (!size.enabled || !size.separateAxes || size.x.Evaluate(.5f)!=.5f || size.y.constant!=.5f) return 6;
        main.startColor = new ParticleSystem.MinMaxGradient(Color.red, Color.blue);
        var tint = ps.colorOverLifetime;
        tint.enabled = true;
        tint.color = new Color(.5f,.25f,.75f,.375f);
        if (!tint.enabled || tint.color.color.a!=.375f) return 8;
        var rotation = ps.rotationOverLifetime;
        rotation.enabled = true;
        rotation.z = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0,-4,1,4));
        rotation.zMultiplier = 2f;
        if (!rotation.enabled || rotation.zMultiplier!=2f || rotation.z.Evaluate(.25f)!=-4f) return 7;
        main.simulationSpace = ParticleSystemSimulationSpace.World;
        var v = ps.velocityOverLifetime;
        v.enabled = true;
        v.space = ParticleSystemSimulationSpace.World;
        v.x = new ParticleSystem.MinMaxCurve(2f, AnimationCurve.Linear(0,0,1,4));
        v.xMultiplier = 3f;
        if (v.x.Evaluate(.25f)!=3f || v.xMultiplier!=3f) return 3;
        v.x = new ParticleSystem.MinMaxCurve(2f, AnimationCurve.Linear(0,0,1,4));
        if (v.xMultiplier!=2f) return 4;
        v.y = new ParticleSystem.MinMaxCurve(1f,5f);
        v.z = 0f;
        var f = ps.forceOverLifetime;
        f.enabled = true;
        f.space = ParticleSystemSimulationSpace.World;
        f.randomized = true;
        if (!f.randomized) return 5;
        f.z = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0,0,1,8));
        if (!v.enabled || !f.enabled || v.space != ParticleSystemSimulationSpace.World || f.space != v.space) return 1;
        if (v.x.Evaluate(.25f)!=2f || f.z.Evaluate(.75f)!=6f || v.y.constantMin!=1f || v.y.constantMax!=5f) return 2;
        return 0;
    }
}
