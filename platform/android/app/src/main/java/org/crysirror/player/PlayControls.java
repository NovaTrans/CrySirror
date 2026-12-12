// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.app.Dialog;
import android.content.res.ColorStateList;
import android.graphics.*;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.os.Build;
import android.text.TextUtils;
import android.view.*;
import android.widget.*;

/** A transient panel in its own focus scope. Opening it never resizes the game surface. */
final class PlayControls {
    interface Actions {
        void mouse(boolean value);
        void gamepad(boolean value);
        void menu();
        void settings();
        void library();
        void close();
    }
    private final MainActivity host;
    private final Actions actions;
    private final String title;
    private final TouchGamepad pad;
    private final float density;
    private Dialog panel;
    private View handle;
    private static final int WHITE = 0xfffafbff, MUTED = 0xffc0c9d6, DARK = 0xff101620;
    private static final int CROSS = 1, HAND = 2, MOUSE = 3, PAD = 4, SLIDERS = 5, MENU = 6, LIBRARY = 7,
                             POWER = 8, NEXT = 9;

    PlayControls(MainActivity host, String title, TouchGamepad pad, Actions actions) {
        this.host = host;
        this.title = title;
        this.pad = pad;
        this.actions = actions;
        density = host.getResources().getDisplayMetrics().density;
    }

    private int dp(float n) {
        return Math.round(n * density);
    }
    private GradientDrawable shape(int fill, float radius, int stroke) {
        GradientDrawable d = new GradientDrawable();
        d.setCornerRadius(dp(radius));
        d.setColor(fill);
        if (stroke != 0)
            d.setStroke(Math.max(1, dp(.65f)), stroke);
        return d;
    }
    private void surface(View view, int color, int radius, int stroke) {
        view.setBackground(
            new RippleDrawable(ColorStateList.valueOf(0x38b3e5ff), shape(color, radius, stroke), null));
    }

    void install(FrameLayout stage) {
        handle = new ControlHandle(stage, host.getPreferences(0), this::show);
    }

    void dismiss() {
        if (panel != null)
            panel.dismiss();
        panel = null;
    }
    private void run(Runnable action) {
        dismiss();
        if (host.isPlaying())
            action.run();
    }
    private LinearLayout row() {
        LinearLayout row = new LinearLayout(host);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setOrientation(LinearLayout.HORIZONTAL);
        return row;
    }
    private TextView text(String value, int size, int color) {
        TextView label = new TextView(host);
        label.setText(value);
        label.setTextColor(color);
        label.setTextSize(size);
        label.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        label.setGravity(Gravity.CENTER_VERTICAL);
        label.setSingleLine();
        label.setEllipsize(TextUtils.TruncateAt.END);
        return label;
    }
    private LinearLayout item(String label, int icon, int color, Runnable action) {
        LinearLayout line = row();
        line.setFocusable(true);
        line.setContentDescription(label);
        if (action != null)
            line.setOnClickListener(v -> run(action));
        line.setPadding(dp(13), 0, dp(13), 0);
        line.addView(new Glyph(icon, color), dp(22), dp(22));
        TextView name = text(label, 15, color);
        name.setPadding(dp(12), 0, 0, 0);
        line.addView(name, new LinearLayout.LayoutParams(0, -2, 1));
        surface(line, 0x01000000, 16, 0);
        return line;
    }
    private void divider(LinearLayout group) {
        View line = new View(host);
        line.setBackgroundColor(0x24ffffff);
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(-1, Math.max(1, dp(.5f)));
        p.setMarginStart(dp(47));
        group.addView(line, p);
    }
    private void section(LinearLayout content, View child, int height, int gap) {
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(-1, height);
        p.topMargin = dp(gap);
        content.addView(child, p);
    }

    private void show() {
        if (panel != null || !host.isPlaying())
            return;
        pad.cancelTouches();
        Dialog dialog = new Dialog(host, android.R.style.Theme_Material_Dialog_NoActionBar);
        panel = dialog;
        dialog.setCanceledOnTouchOutside(true);
        handle.setVisibility(View.INVISIBLE);
        dialog.setOnDismissListener(d -> {
            if (panel == dialog)
                panel = null;
            if (panel == null)
                handle.setVisibility(View.VISIBLE);
        });
        Window window = dialog.getWindow();
        boolean blur = Build.VERSION.SDK_INT >= 31 && host.getWindowManager().isCrossWindowBlurEnabled();
        GradientDrawable glass = shape(0, 30, 0x77ffffff);
        glass.setOrientation(GradientDrawable.Orientation.TL_BR);
        glass.setColors(blur ? new int[] {0xec364255, 0xe41e2737, 0xf0131824}
                             : new int[] {0xf7394659, 0xf8202939, 0xfa151c29});
        window.setBackgroundDrawable(glass);
        window.setDimAmount(.22f);
        View root = host.getWindow().getDecorView();
        float centerX = handle.getX() + handle.getWidth() / 2f;
        float centerY = handle.getY() + handle.getHeight() / 2f;
        window.setGravity(Gravity.LEFT | Gravity.TOP);
        WindowManager.LayoutParams params = window.getAttributes();
        int width = Math.max(dp(190), Math.min(dp(320), root.getWidth() - dp(28)));
        params.x = Math.max(
            dp(12), Math.min(root.getWidth() - width - dp(12), Math.round(centerX - width / 2f)));
        params.y = Math.max(dp(12), Math.min(root.getHeight() - dp(396), Math.round(centerY - dp(192))));
        window.setAttributes(params);
        window.getDecorView().setClipToOutline(true);
        ScrollView scroll = new ScrollView(host);
        scroll.setVerticalScrollBarEnabled(false);
        LinearLayout body = new LinearLayout(host);
        body.setOrientation(LinearLayout.VERTICAL);
        body.setPadding(dp(16), dp(14), dp(16), dp(16));
        scroll.addView(body);

        LinearLayout heading = row();
        TextView name = text(title, 19, WHITE);
        name.setPadding(dp(5), 0, dp(8), 0);
        heading.addView(name, new LinearLayout.LayoutParams(0, -1, 1));
        Glyph close = new Glyph(CROSS, WHITE);
        close.setContentDescription("Dismiss controls");
        close.setFocusable(true);
        close.setOnClickListener(v -> dismiss());
        surface(close, 0x22ffffff, 24, 0x22ffffff);
        heading.addView(close, dp(38), dp(38));
        section(body, heading, dp(42), 0);

        LinearLayout modes = row();
        modes.setBackground(shape(0x55030814, 24, 0x20ffffff));
        modes.setPadding(dp(4), dp(4), dp(4), dp(4));
        section(body, modes, dp(48), 12);
        TextView hint = text("", 12, MUTED);
        hint.setSingleLine(false);
        hint.setMinLines(2);
        hint.setTypeface(Typeface.DEFAULT);
        hint.setGravity(Gravity.CENTER);
        section(body, hint, -2, 8);
        Runnable refresh = () -> {
            boolean mouse = pad.mouse.enabled();
            for (int i = 0; i < 2; i++) {
                boolean chosen = mouse == (i == 1);
                LinearLayout segment = (LinearLayout) modes.getChildAt(i);
                int color = chosen ? DARK : WHITE;
                segment.setSelected(chosen);
                surface(segment, chosen ? 0xffe9f4ff : 0x01000000, 22, chosen ? 0x99ffffff : 0);
                ((Glyph) segment.getChildAt(0)).color(color);
                ((TextView) segment.getChildAt(1)).setTextColor(color);
            }
            hint.setText(mouse ? "Tap to click · Hold to drag\nTwo fingers to right-click or scroll"
                               : "Tap to click where you touch\nSlide a finger to drag");
        };
        for (int i = 0; i < 2; i++) {
            boolean mouse = i == 1;
            LinearLayout segment = row();
            segment.setGravity(Gravity.CENTER);
            segment.setFocusable(true);
            segment.addView(new Glyph(mouse ? MOUSE : HAND, WHITE), dp(21), dp(21));
            TextView label = text(mouse ? "Mouse" : "Touch", 14, WHITE);
            label.setPadding(dp(6), 0, 0, 0);
            segment.addView(label);
            segment.setContentDescription(label.getText());
            segment.setOnClickListener(v -> {
                actions.mouse(mouse);
                refresh.run();
            });
            modes.addView(segment, new LinearLayout.LayoutParams(0, -1, 1));
        }
        refresh.run();
        LinearLayout group = new LinearLayout(host);
        group.setOrientation(LinearLayout.VERTICAL);
        group.setBackground(shape(0x13ffffff, 20, 0x1affffff));
        section(body, group, -2, 9);
        LinearLayout toggle = item("Virtual gamepad", PAD, WHITE, null);
        View control = new View(host) {
            private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
            @Override
            protected void onDraw(Canvas canvas) {
                float h = getHeight(), w = getWidth();
                paint.setColor(pad.isShownOnScreen() ? 0xff38cd89 : 0xff647083);
                canvas.drawRoundRect(0, 0, w, h, h / 2, h / 2, paint);
                paint.setColor(WHITE);
                canvas.drawCircle(
                    pad.isShownOnScreen() ? w - h / 2 : h / 2, h / 2, h / 2 - dp(2), paint);
            }
        };
        toggle.addView(control, dp(44), dp(26));
        Runnable describe = ()
            -> toggle.setContentDescription(
                "Virtual gamepad, " + (pad.isShownOnScreen() ? "on" : "off"));
        describe.run();
        toggle.setOnClickListener(v -> {
            actions.gamepad(!pad.isShownOnScreen());
            control.invalidate();
            describe.run();
        });
        group.addView(toggle, -1, dp(48));
        divider(group);
        LinearLayout settings = item("Input settings", SLIDERS, WHITE, actions::settings);
        settings.addView(new Glyph(NEXT, MUTED), dp(16), dp(16));
        group.addView(settings, -1, dp(48));
        divider(group);
        group.addView(item("Game menu", MENU, WHITE, actions::menu), -1, dp(48));
        LinearLayout bottom = row();
        section(body, bottom, dp(48), 12);
        LinearLayout library = item("Library", LIBRARY, WHITE, actions::library);
        surface(library, 0x1bffffff, 24, 0x20ffffff);
        bottom.addView(library, new LinearLayout.LayoutParams(0, -1, 1));
        bottom.addView(new View(host), dp(9), 1);
        LinearLayout quit = item("Close game", POWER, 0xffffa8a8, actions::close);
        surface(quit, 0x20ff6565, 24, 0x26ff9999);
        bottom.addView(quit, new LinearLayout.LayoutParams(0, -1, 1.22f));
        dialog.setContentView(scroll);
        dialog.show();
        if (Build.VERSION.SDK_INT >= 31 && blur) {
            window.setBackgroundBlurRadius(dp(32));
        }
        window.setLayout(width, ViewGroup.LayoutParams.WRAP_CONTENT);
        if (Build.VERSION.SDK_INT >= 30) {
            window.getInsetsController().hide(WindowInsets.Type.systemBars());
            window.getInsetsController().setSystemBarsBehavior(
                WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
        } else {
            window.getDecorView().setSystemUiVisibility(
                host.getWindow().getDecorView().getSystemUiVisibility());
        }
    }

    private final class Glyph extends View {
        private final Paint pen = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final int icon;
        Glyph(int icon, int color) {
            super(host);
            this.icon = icon;
            pen.setStrokeCap(Paint.Cap.ROUND);
            pen.setStrokeJoin(Paint.Join.ROUND);
            pen.setStrokeWidth(1.8f);
            pen.setColor(color);
        }
        void color(int value) {
            pen.setColor(value);
            invalidate();
        }
        @Override
        protected void onDraw(Canvas c) {
            c.translate(getWidth() / 2f, getHeight() / 2f);
            float unit = Math.min(Math.min(getWidth(), getHeight()), dp(22)) / 24f;
            c.scale(unit, unit);
            pen.setStyle(Paint.Style.STROKE);
            switch (icon) {
                case CROSS:
                    c.drawLine(-5, -5, 5, 5, pen);
                    c.drawLine(5, -5, -5, 5, pen);
                    break;
                case NEXT:
                    c.drawLine(-3, -6, 3, 0, pen);
                    c.drawLine(3, 0, -3, 6, pen);
                    break;
                case MOUSE:
                    c.drawRoundRect(-7, -10, 7, 10, 7, 7, pen);
                    c.drawLine(0, -6, 0, -2, pen);
                    break;
                case HAND:
                    c.drawArc(-9, -11, 3, 1, 153, 235, false, pen);
                    Path finger = new Path();
                    finger.moveTo(-5, 9);
                    finger.lineTo(-10, 2);
                    finger.quadTo(-10, -1, -7, 1);
                    finger.lineTo(-5, 3);
                    finger.lineTo(-5, -5);
                    finger.quadTo(-3, -9, -1, -5);
                    finger.lineTo(-1, 0);
                    finger.lineTo(6, 1);
                    finger.quadTo(10, 2, 6, 9);
                    finger.close();
                    c.drawPath(finger, pen);
                    break;
                case PAD:
                    Path shell = new Path();
                    shell.moveTo(-5, 4);
                    shell.cubicTo(-12, 13, -12, 3, -9, -5);
                    shell.quadTo(-8, -8, 0, -6);
                    shell.quadTo(8, -8, 9, -5);
                    shell.cubicTo(12, 3, 12, 13, 5, 4);
                    shell.close();
                    c.drawPath(shell, pen);
                    c.drawLine(-7, -1, -3, -1, pen);
                    c.drawLine(-5, -3, -5, 1, pen);
                    c.drawCircle(4, 0, .6f, pen);
                    c.drawCircle(7, -3, .6f, pen);
                    break;
                case SLIDERS:
                    for (int i = -1; i <= 1; i++) {
                        float x = i == 0 ? 4 : -4, y = i * 7;
                        c.drawLine(-9, y, x - 3, y, pen);
                        c.drawLine(x + 3, y, 9, y, pen);
                        c.drawCircle(x, y, 2.5f, pen);
                    }
                    break;
                case MENU:
                    for (int i = -1; i <= 1; i++) c.drawLine(-8, i * 6, 8, i * 6, pen);
                    break;
                case LIBRARY:
                    for (int x = -9; x < 9; x += 11)
                        for (int y = -9; y < 9; y += 11)
                            c.drawRoundRect(x, y, x + 7, y + 7, 1.5f, 1.5f, pen);
                    break;
                case POWER:
                    c.drawLine(0, -10, 0, -1, pen);
                    c.drawArc(-9, -8, 9, 10, -55, 290, false, pen);
                    break;
            }
        }
    }
}
