// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import java.util.ArrayList;

final class CoverFlowTest implements CoverFlow.Listener {
    private String selected, played;
    @Override
    public void select(String path) {
        selected = path;
    }
    @Override
    public void play(String path) {
        played = path;
    }

    private void check(boolean condition, String reason) {
        if (!condition)
            throw new AssertionError(reason);
    }

    private CoverFlow layout(MainActivity host, int count, int start) {
        ArrayList<String> paths = new ArrayList<>();
        for (int i = 0; i < count; i++) paths.add("Game " + i);
        selected = paths.get(start);
        played = null;
        CoverFlow flow = new CoverFlow(host, paths, selected, path -> path, Runnable::run, true, this);
        flow.measure(View.MeasureSpec.makeMeasureSpec(1200, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(400, View.MeasureSpec.EXACTLY));
        flow.layout(0, 0, 1200, 400);
        return flow;
    }

    private LibraryCover center(CoverFlow flow, int index) {
        check(flow.getChildCount() <= 5, "Unbounded view count");
        for (int i = 0; i < flow.getChildCount(); i++) {
            LibraryCover card = (LibraryCover) flow.getChildAt(i);
            if (card.getVisibility() == View.VISIBLE && card.isSelected()) {
                check(card.index == index && card.getTranslationX() == 0 && card.getWidth() > 0,
                    "Wrong center at " + index);
                return card;
            }
        }
        throw new AssertionError("Missing center at " + index);
    }

    private void event(CoverFlow flow, int action, float x) {
        long now = SystemClock.uptimeMillis();
        MotionEvent event = MotionEvent.obtain(now, now, action, x, 160, 0);
        try {
            flow.dispatchTouchEvent(event);
        } finally {
            event.recycle();
        }
    }

    void run(MainActivity host) {
        CoverFlow single = layout(host, 1, 0);
        LibraryCover only = center(single, 0);
        Bitmap bitmap = Bitmap.createBitmap(1200, 400, Bitmap.Config.ARGB_8888);
        try {
            single.draw(new Canvas(bitmap));
            check(Color.alpha(bitmap.getPixel(600, 160)) > 0, "Single cover blank on first layout");
        } finally {
            bitmap.recycle();
        }
        only.performClick();
        check("Game 0".equals(played), "Single tap did not launch");
        for (int size = 2; size <= 8; size++) {
            CoverFlow flow = layout(host, size, size - 1);
            center(flow, size - 1);
            for (int i = size - 2; i >= 0; i--) {
                flow.navigate(KeyEvent.KEYCODE_DPAD_LEFT);
                center(flow, i);
            }
            for (int i = 1; i < size; i++) {
                flow.navigate(KeyEvent.KEYCODE_DPAD_RIGHT);
                center(flow, i);
            }
            check(played == null, "Navigation launched a game");
        }
        CoverFlow flow = layout(host, 7, 3);
        center(flow, 3);
        event(flow, MotionEvent.ACTION_DOWN, 600);
        event(flow, MotionEvent.ACTION_MOVE, 475);
        event(flow, MotionEvent.ACTION_MOVE, 370);
        event(flow, MotionEvent.ACTION_UP, 370);
        center(flow, 4);
        check("Game 4".equals(selected) && played == null, "Swipe did not select one game");
        for (int i = 0; i < flow.getChildCount(); i++) {
            LibraryCover card = (LibraryCover) flow.getChildAt(i);
            if (card.index == 3)
                card.performClick();
        }
        check("Game 3".equals(selected) && played == null, "Side cover did not select");
        center(flow, 3).performClick();
        check("Game 3".equals(played), "Centered cover did not launch selected game");
    }
}
