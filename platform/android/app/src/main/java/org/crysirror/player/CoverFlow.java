// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.view.*;
import android.view.accessibility.AccessibilityManager;
import android.view.animation.DecelerateInterpolator;
import java.io.File;
import java.util.List;
import java.util.concurrent.Executor;
import java.util.function.Function;

/** A five-cover window, laid out on the very first measure, including single-game libraries. */
final class CoverFlow extends ViewGroup {
    interface Listener {
        void select(String path);
        void play(String path);
    }
    private final List<String> paths;
    private final Function<String, String> title;
    private final Listener listener;
    private final Executor io;
    private final boolean reduced;
    private final int slop;
    private int selected, center = -1, width, height;
    private float position, start, origin;
    private boolean dragging;
    private ValueAnimator motion;

    CoverFlow(Context context, List<String> paths, String initial, Function<String, String> title,
        Executor io, boolean reduced, Listener listener) {
        super(context);
        this.paths = paths;
        this.title = title;
        this.io = io;
        this.listener = listener;
        AccessibilityManager access = context.getSystemService(AccessibilityManager.class);
        this.reduced = reduced || !ValueAnimator.areAnimatorsEnabled()
            || (access != null && access.isTouchExplorationEnabled());
        slop = ViewConfiguration.get(context).getScaledTouchSlop();
        position = selected = Math.max(0, paths.indexOf(initial));
        setClipChildren(false);
        setFocusable(true);
        setFocusableInTouchMode(false);
        setContentDescription("Game covers. Swipe to select, tap the center cover to play.");
        for (int i = 0; i < Math.min(paths.size(), 5); i++) {
            LibraryCover card = new LibraryCover(context);
            card.setOnClickListener(v -> {
                if (card.index == selected && motion == null)
                    listener.play(paths.get(selected));
                else
                    choose(card.index);
            });
            addView(card);
        }
    }

    @Override
    protected void onMeasure(int w, int h) {
        int available = MeasureSpec.getSize(w);
        int space = MeasureSpec.getSize(h);
        setMeasuredDimension(available, space);
        height = Math.max(1, Math.min(Math.round(space * .83f), Math.round(available * .71f)));
        width = Math.max(1, Math.round(height * .735f));
        for (int i = 0; i < getChildCount(); i++)
            getChildAt(i).measure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY),
                MeasureSpec.makeMeasureSpec(Math.round(height * 1.14f), MeasureSpec.EXACTLY));
    }

    @Override
    protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        int x = (getWidth() - width) / 2;
        int y = Math.round((getHeight() - height) * .35f);
        for (int i = 0; i < getChildCount(); i++) {
            View card = getChildAt(i);
            card.layout(x, y, x + width, y + card.getMeasuredHeight());
            card.setPivotX(width * .5f);
            card.setPivotY(height * .5f);
            card.setCameraDistance(width * 11f);
        }
        place();
    }

    private void place() {
        int focus = Math.round(position);
        if (focus != center) {
            center = focus;
            // Consecutive indices occupy distinct slots, so only the entering edge reloads.
            for (int i = 0; i < getChildCount(); i++) {
                int first = center - 2;
                int index = paths.size() <= 5 ? i : first + Math.floorMod(i - first, 5);
                LibraryCover card = (LibraryCover) getChildAt(i);
                if (index < 0 || index >= paths.size() || Math.abs(index - center) > 2) {
                    card.unbind();
                } else if (index != card.index) {
                    String path = paths.get(index);
                    card.bind(index, title.apply(path));
                    int request = card.generation;
                    io.execute(() -> {
                        if (card.generation != request)
                            return;
                        Bitmap image = thumbnail(path);
                        if (image != null && card.generation == request)
                            post(() -> {
                                if (card.generation == request)
                                    card.art(image);
                            });
                    });
                }
            }
        }
        for (int i = 0; i < getChildCount(); i++) {
            LibraryCover card = (LibraryCover) getChildAt(i);
            if (card.index < 0)
                continue;
            float d = card.index - position;
            float distance = Math.abs(d);
            float side = Math.min(1, distance);
            float scale = reduced ? 1 : 1 - .19f * side - .09f * Math.max(0, distance - 1);
            float offset = reduced ? distance * 1.08f : side * .835f + Math.max(0, distance - 1) * .48f;
            card.setTranslationX(Math.copySign(width * offset, d));
            card.setTranslationZ(3 - distance);
            card.setScaleX(scale);
            card.setScaleY(scale);
            card.setRotationY(reduced ? 0 : -Math.signum(d) * side * 47);
            card.setAlpha(Math.min(1, Math.max(0, (2.5f - distance) * 2)));
            card.dim(.23f * side + .22f * Math.max(0, distance - 1));
            card.setSelected(card.index == selected);
        }
    }

    private void cancelMotion() {
        if (motion != null) {
            motion.cancel();
            motion = null;
        }
    }

    private void choose(int index) {
        cancelMotion();
        index = Math.max(0, Math.min(paths.size() - 1, index));
        if (selected != index) {
            selected = index;
            listener.select(paths.get(index));
        }
        if (reduced || position == index) {
            position = index;
            place();
            return;
        }
        motion = ValueAnimator.ofFloat(position, index);
        motion.setInterpolator(new DecelerateInterpolator(1.6f));
        motion.setDuration(240);
        motion.addUpdateListener(anim -> {
            position = (float) anim.getAnimatedValue();
            place();
            if (anim.getAnimatedFraction() >= 1f)
                motion = null;
        });
        motion.start();
    }

    boolean navigate(int key) {
        if (key == KeyEvent.KEYCODE_DPAD_LEFT || key == KeyEvent.KEYCODE_DPAD_RIGHT) {
            choose(selected + (key == KeyEvent.KEYCODE_DPAD_LEFT ? -1 : 1));
            return true;
        }
        return false;
    }

    @Override
    public boolean onInterceptTouchEvent(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
            start = event.getX();
            origin = position;
            dragging = false;
        }
        return event.getActionMasked() == MotionEvent.ACTION_MOVE
            && Math.abs(event.getX() - start) > slop;
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        float dx = start - event.getX();
        float stride = Math.max(1, width * .91f);
        if (event.getActionMasked() == MotionEvent.ACTION_MOVE && (dragging || Math.abs(dx) > slop)) {
            cancelMotion();
            dragging = true;
            position = Math.max(0, Math.min(paths.size() - 1, origin + dx / stride));
            place();
        } else if (event.getActionMasked() == MotionEvent.ACTION_UP) {
            if (Math.abs(dx) > slop) {
                int target = Math.round(origin + dx / stride);
                if (target == selected && Math.abs(dx) > stride * .14f)
                    target += dx > 0 ? 1 : -1;
                choose(target);
            } else
                choose(selected);
        } else if (event.getActionMasked() == MotionEvent.ACTION_CANCEL) {
            choose(selected);
        }
        return true;
    }

    @Override
    protected void onDetachedFromWindow() {
        cancelMotion();
        center = -1;
        for (int i = 0; i < getChildCount(); i++) ((LibraryCover) getChildAt(i)).unbind();
        super.onDetachedFromWindow();
    }
    private static Bitmap thumbnail(String path) {
        for (String name : new String[] {"cover.jpg", "cover.png", "folder.jpg"}) {
            File file = new File(path, name);
            if (file.length() == 0 || file.length() > 16 * 1024 * 1024)
                continue;
            BitmapFactory.Options o = new BitmapFactory.Options();
            o.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(file.getPath(), o);
            if (o.outWidth <= 0 || o.outHeight <= 0 || o.outWidth > 8192 || o.outHeight > 8192
                || (long) o.outWidth * o.outHeight > 16777216)
                continue;
            o.inSampleSize = 1;
            while (Math.max(o.outWidth, o.outHeight) / o.inSampleSize > 640) o.inSampleSize *= 2;
            o.inJustDecodeBounds = false;
            try {
                Bitmap b = BitmapFactory.decodeFile(file.getPath(), o);
                if (b != null)
                    return b;
            } catch (OutOfMemoryError exhausted) {
                return null;
            } catch (IllegalArgumentException ignored) {
            }
        }
        return null;
    }
}
