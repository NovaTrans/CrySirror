// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;

/** Exercise hit testing through the parent, including the handle moving under the finger. */
final class ControlHandleTest {
    private int opens;
    private long down;
    private FrameLayout stage;
    private ControlHandle handle;

    private void create(Context context, SharedPreferences prefs, int w, int h) {
        stage = new FrameLayout(context);
        handle = new ControlHandle(stage, prefs, () -> opens++);
        stage.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY),
                      View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY));
        stage.layout(0, 0, w, h);
    }

    private void send(int action, float x, float y) {
        long now = SystemClock.uptimeMillis();
        if (action == MotionEvent.ACTION_DOWN)
            down = now;
        MotionEvent event = MotionEvent.obtain(down, now, action, x, y, 0);
        try {
            if (!stage.dispatchTouchEvent(event))
                throw new AssertionError("Handle lost gesture " + action);
        } finally {
            event.recycle();
        }
    }

    private void drag(float x, float y, boolean cancel) {
        float fromX = handle.getX() + handle.getWidth() / 2f;
        float fromY = handle.getY() + handle.getHeight() / 2f;
        send(MotionEvent.ACTION_DOWN, fromX, fromY);
        send(MotionEvent.ACTION_MOVE, (fromX + x) / 2, (fromY + y) / 2);
        send(MotionEvent.ACTION_MOVE, x, y);
        send(cancel ? MotionEvent.ACTION_CANCEL : MotionEvent.ACTION_UP, x, y);
    }

    private void expect(float x, float y) {
        float cx = handle.getX() + handle.getWidth() / 2f, cy = handle.getY() + handle.getHeight() / 2f;
        if (opens != 0 || Math.abs(cx - x) > .5 || Math.abs(cy - y) > .5)
            throw new AssertionError("Expected dock at " + x + "," + y + " got " + cx + "," + cy
                                     + " opens=" + opens);
    }

    void run(Context context) {
        SharedPreferences prefs = context.getSharedPreferences("test.control.dock", 0);
        prefs.edit().clear().putBoolean("library.reduceMotion", true).apply();
        create(context, prefs, 1200, 900);
        float r = handle.getWidth() / 2f;
        drag(367, r + 20, false);
        expect(367, r);
        drag(r + 34, 537, false);
        expect(r, 537);
        drag(790, 900 - r - 15, false);
        expect(790, 900 - r);
        drag(1200 - r - 44, 297, false);
        expect(1200 - r, 297);
        drag(402, 480, true);
        expect(1200 - r, 297);
        create(context, prefs, 900, 1200);
        float y = r + (297 - r) * (1200 - 2 * r) / (900 - 2 * r);
        expect(900 - r, y);
        send(MotionEvent.ACTION_DOWN, 900 - r, y);
        send(MotionEvent.ACTION_UP, 900 - r - 1, y + 1);
        if (opens != 1)
            throw new AssertionError("Tap failed to open panel exactly once");
        prefs.edit().clear().apply();
    }
}
