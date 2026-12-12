// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.util.SparseBooleanArray;
import android.view.MotionEvent;
import android.view.View;
import org.json.JSONObject;

/** Relative input only. The game owns pointer feedback. */
final class TouchMouse {
    private final View view;
    private final MobileControllers input;
    private final Runnable hold = () -> send("hold", 0, 0, 0, 0);
    private final float density;
    private boolean enabled;
    private int surfaceWidth, surfaceHeight;
    private int contacts;

    TouchMouse(View view, MobileControllers input) {
        this.view = view;
        this.input = input;
        density = view.getResources().getDisplayMetrics().density;
    }

    boolean enabled() {
        return enabled;
    }

    void setEnabled(boolean value) {
        if (value == enabled)
            return;
        enabled = value;
        view.removeCallbacks(hold);
        contacts = 0;
        if (enabled)
            sync();
        else
            input.request("trackpad", "phase", "disable");
    }

    void surface(int width, int height) {
        surfaceWidth = width;
        surfaceHeight = height;
        sync();
    }

    void sync() {
        view.removeCallbacks(hold);
        contacts = 0;
        if (enabled)
            send("sync", 0, 0, 0, 0);
    }

    void cancel() {
        view.removeCallbacks(hold);
        contacts = 0;
        if (enabled)
            send("cancel", 0, 0, 0, 0);
    }

    private void send(String phase, int count, float cx, float cy, long time) {
        int w = view.getWidth(), h = view.getHeight();
        if (!enabled || w < density || h < density)
            return;
        int pw = surfaceWidth > 0 ? surfaceWidth : w, ph = surfaceHeight > 0 ? surfaceHeight : h;
        JSONObject r = input.request("trackpad", "phase", phase, "count", count, "ms", time, "x",
            cx / density, "y", cy / density, "width", w / density, "height", h / density, "pixelWidth",
            pw, "pixelHeight", ph);
        if (!r.has("x"))
            return;
        int delay = r.optInt("holdMs");
        if (delay > 0)
            view.postDelayed(hold, delay);
    }

    void route(MotionEvent event, SparseBooleanArray buttons) {
        int count = 0, action = event.getActionMasked();
        boolean lift = action == MotionEvent.ACTION_POINTER_UP || action == MotionEvent.ACTION_UP;
        float cx = 0, cy = 0;
        for (int i = 0; i < event.getPointerCount(); i++) {
            if ((lift && event.getActionIndex() == i) || buttons.get(event.getPointerId(i)))
                continue;
            count++;
            cx += event.getX(i);
            cy += event.getY(i);
        }
        if (contacts == 0 && count == 0)
            return;
        // After cancellation, ignore still-down fingers until a fresh contact.
        if (contacts == 0 && action != MotionEvent.ACTION_DOWN
            && action != MotionEvent.ACTION_POINTER_DOWN)
            return;
        contacts = count;
        if (count != 1)
            view.removeCallbacks(hold);
        send("sample", count, cx / Math.max(count, 1), cy / Math.max(count, 1), event.getEventTime());
    }
}
