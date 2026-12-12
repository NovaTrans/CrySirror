// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.graphics.Canvas;
import android.graphics.Paint;
import android.util.SparseBooleanArray;
import android.view.MotionEvent;
import android.view.View;
import org.json.JSONArray;
import org.json.JSONObject;

/** Drawn above the game surface. Each contact belongs to the pad or game until lift. */
final class TouchGamepad extends View {
    interface Pointer {
        void send(float x, float y, boolean down);
    }

    private final MainActivity activity;
    private final MobileControllers input;
    private final Pointer pointer;
    final TouchMouse mouse;
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final SparseBooleanArray fingers = new SparseBooleanArray();
    private Key[] keys = new Key[0];
    private int pointerId = -1;
    private float pointerX, pointerY;
    private int held;
    private boolean enabled;

    private static final class Key {
        final String label;
        final int bit;
        final float x, y, radius;

        Key(JSONObject key, float density) {
            label = key.optString("label");
            bit = key.optInt("bit");
            x = (float)key.optDouble("x") * density;
            y = (float)key.optDouble("y") * density;
            radius = (float)key.optDouble("radius") * density;
        }
    }

    TouchGamepad(MainActivity activity, MobileControllers input, Pointer pointer) {
        super(activity);
        this.activity = activity;
        this.input = input;
        this.pointer = pointer;
        mouse = new TouchMouse(this,input);
        paint.setTextAlign(Paint.Align.CENTER);
        paint.setFakeBoldText(true);
        setVisibility(INVISIBLE);
    }

    boolean isShownOnScreen() {return enabled;}

    boolean setShown(boolean show) {
        if (enabled == show) return enabled;
        cancelTouches();
        if (show) {
            if (input.request("touch_connect").has("error")) return false;
        } else {
            input.request("touch_disconnect");
        }
        enabled = show;
        refreshVisibility();
        return enabled;
    }

    void setMouse(boolean value) {
        cancelTouches();
        mouse.setEnabled(value);
        refreshVisibility();
    }

    private void refreshVisibility() {
        setVisibility(enabled || mouse.enabled() ? VISIBLE : INVISIBLE);
        invalidate();
    }

    @Override protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        cancelTouches();
        mouse.sync();
        keys = new Key[0];
        float density = getResources().getDisplayMetrics().density;
        if (w < density || h < density) return;
        JSONObject layout = activity.mobileCommand(MainActivity.object("op","mobile_input",
            "kind","touch_layout","width",w/density,"height",h/density));
        JSONArray list = layout.optJSONArray("keys");
        if (list == null) {
            activity.inputError(layout.optString("error", "Touch layout unavailable"));
            return;
        }
        keys = new Key[list.length()];
        for (int i=0; i<keys.length; i++) keys[i] = new Key(list.optJSONObject(i), density);
    }

    @Override protected void onDraw(Canvas canvas) {
        if (!enabled) return;
        for (Key key: keys) {
            boolean active = (held & key.bit) != 0;
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(active ? 0xe6aceaff : 0x88101824);
            canvas.drawCircle(key.x, key.y, key.radius, paint);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(getResources().getDisplayMetrics().density);
            paint.setColor(0xccffffff);
            canvas.drawCircle(key.x, key.y, key.radius, paint);
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(active ? 0xff102030 : 0xffffffff);
            paint.setTextSize(key.radius * (key.label.length() > 2 ? 0.48f : 0.86f));
            canvas.drawText(key.label, key.x, key.y - (paint.ascent()+paint.descent())/2, paint);
        }
    }

    private int hit(float x, float y) {
        if (!enabled) return 0;
        for (Key key: keys) {
            float dx=x-key.x, dy=y-key.y;
            if (dx*dx + dy*dy <= key.radius*key.radius) return key.bit;
        }
        return 0;
    }

    private void update(int mask) {
        if (mask == held) return;
        held = mask;
        input.request("touch_buttons", "mask", mask);
        invalidate();
    }

    void cancelTouches() {
        mouse.cancel();
        fingers.clear();
        update(0);
        if (pointerId >= 0) pointer.send(pointerX, pointerY, false);
        pointerId = -1;
    }

    // Called on the SurfaceView so empty space and buttons share a single gesture stream.
    boolean route(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_CANCEL) {
            cancelTouches();
            return true;
        }
        int index = event.getActionIndex();
        int changed = event.getPointerId(index);
        if (action == MotionEvent.ACTION_DOWN) cancelTouches();
        if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) {
            if (hit(event.getX(index), event.getY(index)) != 0) fingers.put(changed, true);
            else if (!mouse.enabled() && pointerId < 0) pointerId = changed;
        }
        boolean lifting = action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP;
        if (lifting) fingers.delete(changed);
        int mask = 0;
        for (int i=0; i<event.getPointerCount(); i++) {
            int id = event.getPointerId(i);
            if (fingers.get(id)) mask |= hit(event.getX(i), event.getY(i));
            if (id == pointerId) {
                boolean release = lifting && changed == id;
                pointerX = event.getX(i);
                pointerY = event.getY(i);
                pointer.send(pointerX, pointerY, !release);
                if (release) pointerId = -1;
            }
        }
        if (mouse.enabled()) mouse.route(event,fingers);
        update(mask);
        return true;
    }
}
