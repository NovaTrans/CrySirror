// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.animation.ValueAnimator;
import android.content.SharedPreferences;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Rect;
import android.os.Build;
import android.view.*;
import android.widget.FrameLayout;

/** Store an edge and a fraction of its available length, never device pixels. */
final class ControlHandle extends View {
    private static final String EDGE = "controls.edge", OFFSET = "controls.offset";
    private final SharedPreferences prefs;
    private final FrameLayout stage;
    private final int slop;
    private final float density;
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Rect safe = new Rect();
    private int edge, pointer = -1;
    private float offset, originX, originY, startX, startY;
    private boolean dragging;

    ControlHandle(FrameLayout stage, SharedPreferences prefs, Runnable open) {
        super(stage.getContext());
        this.prefs = prefs;
        this.stage = stage;
        density = getResources().getDisplayMetrics().density;
        slop = ViewConfiguration.get(getContext()).getScaledTouchSlop();
        edge = prefs.getInt(EDGE, Gravity.RIGHT);
        offset = prefs.getFloat(OFFSET, .5f);
        setFocusable(true);
        setContentDescription("Game controls. Drag to dock on any edge.");
        setOnClickListener(v -> open.run());
        int side = Math.round(48 * density);
        if (Build.VERSION.SDK_INT >= 29)
            setSystemGestureExclusionRects(java.util.Collections.singletonList(new Rect(0, 0, side, side)));
        stage.addView(this, new FrameLayout.LayoutParams(side, side, Gravity.LEFT | Gravity.TOP));
        stage.addOnLayoutChangeListener((v, l, t, r, b, oldL, oldT, oldR, oldB) -> {
            if (r - l != oldR - oldL || b - t != oldB - oldT)
                restore();
        });
        setOnApplyWindowInsetsListener((v, insets) -> {
            Rect next = new Rect();
            DisplayCutout cutout = insets.getDisplayCutout();
            if (cutout != null)
                next.set(cutout.getSafeInsetLeft(), cutout.getSafeInsetTop(), cutout.getSafeInsetRight(),
                    cutout.getSafeInsetBottom());
            if (Build.VERSION.SDK_INT >= 29) {
                android.graphics.Insets gestures = insets.getMandatorySystemGestureInsets();
                next.bottom = Math.max(next.bottom, gestures.bottom);
                next.top = Math.max(next.top, gestures.top);
            }
            // Pulling down from the immersive status area always belongs to Android.
            if (Build.VERSION.SDK_INT >= 30) {
                int bar = insets.getInsetsIgnoringVisibility(WindowInsets.Type.statusBars()).top;
                next.top = Math.max(next.top, bar);
            } else {
                next.top = Math.max(next.top, insets.getStableInsetTop());
            }
            if (!safe.equals(next)) {
                safe.set(next);
                restore();
            }
            return insets;
        });
    }

    private float right() {
        return Math.max(safe.left, stage.getWidth() - getWidth() - safe.right);
    }
    private float bottom() {
        return Math.max(safe.top, stage.getHeight() - getHeight() - safe.bottom);
    }
    private static float clamp(float v, float lo, float hi) {
        return Math.max(lo, Math.min(v, hi));
    }

    private void restore() {
        animate().cancel();
        pointer = -1;
        dragging = false;
        setPressed(false);
        dock(false);
    }

    private void dock(boolean animateSnap) {
        float x = safe.left + (right() - safe.left) * offset;
        float y = safe.top + (bottom() - safe.top) * offset;
        if (edge == Gravity.TOP)
            y = safe.top;
        else if (edge == Gravity.BOTTOM)
            y = bottom();
        else {
            x = edge == Gravity.LEFT ? safe.left : right();
            if (!prefs.contains(EDGE) && stage.getHeight() < 360 * density)
                y = clamp(y - stage.getHeight() * .095f, safe.top, bottom());
        }
        if (animateSnap && ValueAnimator.areAnimatorsEnabled()
            && !prefs.getBoolean("library.reduceMotion", false))
            animate().x(x).y(y).setDuration(175).start();
        else {
            setX(x);
            setY(y);
        }
    }

    private void commit() {
        float x = getX() - safe.left, y = getY() - safe.top, w = right() - safe.left,
              h = bottom() - safe.top;
        if (Math.min(x, w - x) <= Math.min(y, h - y)) {
            edge = x < w * .5f ? Gravity.LEFT : Gravity.RIGHT;
            offset = y / Math.max(1, h);
        } else {
            edge = y < h * .5f ? Gravity.TOP : Gravity.BOTTOM;
            offset = x / Math.max(1, w);
        }
        prefs.edit().putInt(EDGE, edge).putFloat(OFFSET, offset).apply();
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            animate().cancel();
            pointer = event.getPointerId(0);
            originX = getX();
            originY = getY();
            startX = originX + event.getX();
            startY = originY + event.getY();
            dragging = false;
            setPressed(true);
            return true;
        }
        if (action == MotionEvent.ACTION_CANCEL) {
            restore();
            return true;
        }
        int i = event.findPointerIndex(pointer);
        if (i < 0)
            return true;
        float dx = getX() + event.getX(i) - startX, dy = getY() + event.getY(i) - startY;
        if (!dragging && Math.hypot(dx, dy) > slop)
            dragging = true;
        if (dragging) {
            setX(clamp(originX + dx, safe.left, right()));
            setY(clamp(originY + dy, safe.top, bottom()));
        }
        if (action == MotionEvent.ACTION_UP
            || (action == MotionEvent.ACTION_POINTER_UP && event.getActionIndex() == i)) {
            pointer = -1;
            setPressed(false);
            if (dragging) {
                commit();
                dragging = false;
                dock(true);
            } else {
                dock(false);
                performClick();
            }
        }
        return true;
    }

    @Override
    protected void drawableStateChanged() {
        super.drawableStateChanged();
        invalidate();
    }
    @Override
    protected void onDraw(Canvas c) {
        c.translate(getWidth() / 2f, getHeight() / 2f);
        c.scale(density, density);
        float radius = isPressed() ? 19 : 16;
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(isPressed() || isFocused() ? 0xe2324863 : 0x90111a27);
        c.drawCircle(0, 0, radius, paint);
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(.85f);
        paint.setColor(0x9affffff);
        c.drawCircle(0, 0, radius, paint);
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(Color.WHITE);
        for (int i = -1; i <= 1; i++) c.drawCircle(i * 5.5f, 0, 1.55f, paint);
    }
}
