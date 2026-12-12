// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.SurfaceView;
import android.view.View;
import android.widget.FrameLayout;
import org.json.JSONArray;
import org.json.JSONObject;

final class TouchGamepadTest {
    private final TouchGamepad pad;
    private final FrameLayout stage;
    private final MobileControllers input;
    private final JSONArray keys;
    private final float density;
    private int pointerEvents;
    private boolean pointerDown;

    TouchGamepadTest(MainActivity activity) {
        input = new MobileControllers(activity);
        pad = new TouchGamepad(activity, input, (x,y,down) -> {
            pointerEvents++;
            pointerDown = down;
        });
        density = activity.getResources().getDisplayMetrics().density;
        stage = new FrameLayout(activity);
        SurfaceView surface = new SurfaceView(activity);
        surface.setOnTouchListener((v,event) -> pad.route(event));
        stage.addView(surface);
        stage.addView(pad);
        stage.measure(View.MeasureSpec.makeMeasureSpec(Math.round(700*density), View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(Math.round(300*density), View.MeasureSpec.EXACTLY));
        stage.layout(0, 0, stage.getMeasuredWidth(), stage.getMeasuredHeight());
        keys = activity.mobileCommand(MainActivity.object("op","mobile_input",
            "kind","touch_layout","width",700,"height",300)).optJSONArray("keys");
    }

    private void check(boolean ok, String message) {
        if (!ok) throw new AssertionError(message);
    }

    private void send(int action, String... labels) {
        MotionEvent.PointerProperties[] ids = new MotionEvent.PointerProperties[labels.length];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[labels.length];
        for (int i=0; i<labels.length; i++) {
            ids[i] = new MotionEvent.PointerProperties();
            ids[i].id = 3+i;
            ids[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
            coords[i].x = 350*density;
            coords[i].y = 150*density;
            for (int k=0; k<keys.length(); k++) {
                JSONObject key = keys.optJSONObject(k);
                if (labels[i].equals(key.optString("label"))) {
                    coords[i].x = (float)key.optDouble("x")*density;
                    coords[i].y = (float)key.optDouble("y")*density;
                }
            }
        }
        long now = SystemClock.uptimeMillis();
        MotionEvent event = MotionEvent.obtain(now,now,action,labels.length,ids,coords,
            0,0,1,1,0,0,InputDevice.SOURCE_TOUCHSCREEN,0);
        try { check(stage.dispatchTouchEvent(event), "Touch lost in overlay"); } finally { event.recycle(); }
    }

    private int sampleButton(String label) {
        Bitmap image = Bitmap.createBitmap(pad.getWidth(), pad.getHeight(), Bitmap.Config.ARGB_8888);
        try {
            pad.draw(new Canvas(image));
            check(image.getPixel(image.getWidth()/2,image.getHeight()/2)==0, "Game center obscured");
            for (int k=0; k<keys.length(); k++) {
                JSONObject key = keys.optJSONObject(k);
                if (label.equals(key.optString("label"))) {
                    int x = Math.round((float)key.optDouble("x")*density);
                    int y = Math.round((float)(key.optDouble("y")+0.75*key.optDouble("radius"))*density);
                    return image.getPixel(x,y);
                }
            }
            throw new AssertionError("No button "+label);
        } finally { image.recycle(); }
    }

    private boolean cursorAtCenter() {
        Bitmap image=Bitmap.createBitmap(pad.getWidth(),pad.getHeight(),Bitmap.Config.ARGB_8888);
        try {
            pad.draw(new Canvas(image));
            int x=image.getWidth()/2+Math.round(4*density);
            int y=image.getHeight()/2+Math.round(9*density);
            return Color.alpha(image.getPixel(x,y))>0;
        } finally {image.recycle();}
    }

    void run() {
        check(keys != null && keys.length()==14, "Missing touch keys");
        check(pad.getVisibility()==View.INVISIBLE, "Pad must default to hidden");
        send(MotionEvent.ACTION_DOWN, "A");
        check(pointerDown, "Hidden pad consumed game pointer");
        send(MotionEvent.ACTION_UP, "A");
        pointerEvents = 0;
        check(pad.setShown(true), "Touch controller connection failed");
        try {
            JSONArray devices = input.request("poll").optJSONArray("devices");
            input.request("select","index",devices.length()-1);
            int normal = sampleButton("A");
            check(Color.alpha(normal)>0 && Color.alpha(normal)<255, "Expected translucent A");
            send(MotionEvent.ACTION_DOWN, "←");
            send(MotionEvent.ACTION_POINTER_DOWN | (1<<MotionEvent.ACTION_POINTER_INDEX_SHIFT), "←", "A");
            String held = input.request("poll").optString("live");
            check(held.contains("DpadLeft: 1.00") && held.contains("South: 1.00"), held);
            check(Color.blue(sampleButton("A")) > Color.blue(normal), "No A highlight");
            send(MotionEvent.ACTION_MOVE, "→", "A");
            held = input.request("poll").optString("live");
            check(held.contains("DpadRight: 1.00") && held.contains("DpadLeft: 0.00"), held);
            send(MotionEvent.ACTION_POINTER_UP | (1<<MotionEvent.ACTION_POINTER_INDEX_SHIFT), "→", "A");
            held = input.request("poll").optString("live");
            check(held.contains("DpadRight: 1.00") && held.contains("South: 0.00"), held);
            send(MotionEvent.ACTION_MOVE, "");
            check(!input.request("poll").optString("live").contains(": 1.00"), "Slide-out stuck");
            send(MotionEvent.ACTION_UP, "");
            check(pointerEvents==0, "Pad press reached the game pointer");
            send(MotionEvent.ACTION_DOWN, "A");
            send(MotionEvent.ACTION_POINTER_DOWN | (1<<MotionEvent.ACTION_POINTER_INDEX_SHIFT), "A", "A");
            send(MotionEvent.ACTION_POINTER_UP | (1<<MotionEvent.ACTION_POINTER_INDEX_SHIFT), "A", "A");
            check(input.request("poll").optString("live").contains("South: 1.00"), "Released shared key early");
            send(MotionEvent.ACTION_UP, "A");
            check(sampleButton("A")==normal, "A highlight stuck");
            send(MotionEvent.ACTION_DOWN, "");
            send(MotionEvent.ACTION_POINTER_DOWN | (1<<MotionEvent.ACTION_POINTER_INDEX_SHIFT), "", "B");
            check(pointerDown && input.request("poll").optString("live").contains("East: 1.00"),
                "Canvas and gamepad cannot be used simultaneously");
            send(MotionEvent.ACTION_CANCEL, "", "B");
            check(!pointerDown && !input.request("poll").optString("live").contains(": 1.00"), "Cancel stuck");
            int before=pointerEvents;
            pad.setMouse(true);
            check(!cursorAtCenter(), "Trackpad drew a cursor over the game");
            send(MotionEvent.ACTION_DOWN,"A");
            send(MotionEvent.ACTION_POINTER_DOWN | (1<<MotionEvent.ACTION_POINTER_INDEX_SHIFT),"A","");
            send(MotionEvent.ACTION_MOVE,"A","B");
            check(input.request("poll").optString("live").contains("South: 1.00"),"Lost A during move");
            send(MotionEvent.ACTION_CANCEL,"A","B");
            JSONObject pos = input.request("trackpad", "phase", "sync", "width", 700, "height", 300,
                "pixelWidth", 700, "pixelHeight", 300);
            check(pos.optInt("x",350) != 350,"Pad finger counted as second trackpad finger");
            pad.setShown(false);
            check(pad.getVisibility()==View.VISIBLE,"Hiding buttons hid the mouse");
            send(MotionEvent.ACTION_DOWN,"");
            send(MotionEvent.ACTION_UP,"");
            check(pointerEvents==before,"Mouse gesture leaked to direct touch");
            pad.setMouse(false);
            send(MotionEvent.ACTION_DOWN,"");
            check(pointerDown,"Switching back did not restore direct touch");
            send(MotionEvent.ACTION_UP,"");
        } finally {
            pad.setMouse(false);
            pad.setShown(false);
        }
    }
}
