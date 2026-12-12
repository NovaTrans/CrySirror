// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;
public final class ControllerMathTest {
    static void equal(float expected,float actual) {if(Math.abs(expected-actual)>0.0001f)throw new AssertionError(expected+" != "+actual);}
    public static void main(String[] args) {
        equal(0,ControllerMath.axis(0.08f,-1,1,0.1f,false,false));
        equal(-1,ControllerMath.axis(-5,-2,2,0,false,false));
        equal(0.5f,ControllerMath.axis(-1,-2,2,0,false,true));
        equal(0,ControllerMath.axis(-1,-1,1,0,true,false));
        equal(0.5f,ControllerMath.axis(0,-1,1,0,true,false));
        equal(1,ControllerMath.axis(2,0,1,0,true,false));
        equal(0,ControllerMath.axis(Float.NaN,-1,1,0,false,false));
        equal(0,ControllerMath.axis(1,1,1,0,false,false));
        System.out.println("ControllerMath: 8 normalization checks passed");
    }
}
