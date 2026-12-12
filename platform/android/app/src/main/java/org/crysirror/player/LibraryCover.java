// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.content.Context;
import android.graphics.*;
import android.text.Layout;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.view.View;
import java.util.Random;

/** Portrait jacket with a short reflection. Missing art gets a deterministic illustrated cover. */
final class LibraryCover extends View {
    private static final int[][] COLORS = {{0xff0b1741, 0xff5154ac, 0xfffa9276, 0xffffe2a0},
        {0xff00243a, 0xff007d90, 0xff40cdaf, 0xfff4e4ae},
        {0xff24102c, 0xffa52b57, 0xfff47252, 0xffffcd74},
        {0xff07193d, 0xff1567ae, 0xff74daed, 0xffeaf8ff},
        {0xff211449, 0xff6c359b, 0xffe071ac, 0xffffdebe}};
    int index = -1;
    volatile int generation;
    private String title;
    private Bitmap art;
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
    private final Path clip = new Path();
    private final RectF face = new RectF();
    private final Rect crop = new Rect();
    private final Picture illustration = new Picture();
    private final Matrix mirror = new Matrix();
    private final Paint fade = new Paint();
    private int shade;

    LibraryCover(Context context) {
        super(context);
        setVisibility(INVISIBLE);
    }

    void bind(int index, String title) {
        generation++;
        this.index = index;
        this.title = title;
        art = null;
        setContentDescription(title);
        setVisibility(VISIBLE);
        drawJacket();
        invalidate();
    }

    void unbind() {
        generation++;
        index = -1;
        art = null;
        setVisibility(INVISIBLE);
    }

    void art(Bitmap bitmap) {
        art = bitmap;
        crop.set(0, 0, art.getWidth(), art.getHeight());
        float ratio = .735f;
        int dx = Math.max(0, (int) ((crop.width() - ratio * crop.height()) / 2));
        int dy = Math.max(0, (int) ((crop.height() - crop.width() / ratio) / 2));
        crop.inset(dx, dy);
        invalidate();
    }

    void dim(float dim) {
        int alpha = Math.round(dim * 255);
        if (shade != alpha) {
            shade = alpha;
            invalidate();
        }
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        face.set(0, 0, w, h / 1.14f);
        clip.reset();
        clip.addRoundRect(face, w * .042f, w * .042f, Path.Direction.CW);
        mirror.setScale(1, -1);
        mirror.postTranslate(0, face.bottom * 2 + w * .025f);
        fade.setShader(
            new LinearGradient(0, face.bottom, 0, h, 0x57ffffff, 0x00ffffff, Shader.TileMode.CLAMP));
        fade.setXfermode(new PorterDuffXfermode(PorterDuff.Mode.DST_IN));
    }

    @Override
    protected void onDraw(Canvas c) {
        int layer = c.saveLayer(0, face.bottom, getWidth(), getHeight(), null);
        c.clipRect(0, face.bottom, getWidth(), getHeight());
        c.save();
        c.concat(mirror);
        drawFace(c);
        c.restore();
        c.drawRect(0, face.bottom, getWidth(), getHeight(), fade);
        c.restoreToCount(layer);
        drawFace(c);
    }

    private void drawFace(Canvas c) {
        c.save();
        c.clipPath(clip);
        if (art == null)
            c.drawPicture(illustration, face);
        else if (art.hasAlpha())
            c.drawColor(0xff10213c);
        if (art != null)
            c.drawBitmap(art, crop, face, paint);
        if (shade > 0)
            c.drawColor((shade << 24) | 0x00030a1a);
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(Math.max(2, getWidth() * .009f));
        paint.setColor(0x60ffffff);
        c.drawPath(clip, paint);
        paint.setColor(Color.WHITE);
        paint.setStyle(Paint.Style.FILL);
        c.restore();
    }

    private void drawJacket() {
        int seed = title.hashCode();
        Random rng = new Random(seed);
        int[] colors = COLORS[Math.floorMod(seed, COLORS.length)];
        Canvas c = illustration.beginRecording(600, 816);
        Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
        p.setShader(new LinearGradient(0, 0, 0, 595, colors, null, Shader.TileMode.CLAMP));
        c.drawRect(0, 0, 600, 816, p);
        p.setShader(null);
        for (int i = 0; i < 180; i++) {
            p.setColor(Color.argb(50 + rng.nextInt(180), 255, 255, 255));
            c.drawCircle(rng.nextInt(600), rng.nextInt(416), rng.nextFloat() * 1.9f + .4f, p);
        }
        int sun = 195 + rng.nextInt(210);
        p.setColor(0x22ffffff);
        c.drawCircle(sun, 457, 146, p);
        p.setColor(colors[3]);
        c.drawCircle(sun, 457, 114, p);
        for (int layer = 0; layer < 4; layer++) {
            Path ridge = new Path();
            ridge.moveTo(0, 816);
            float phase = rng.nextFloat() * 6;
            for (int x = 0; x <= 600; x += 4) {
                float slope = Math.abs(x - sun) / 300f;
                float y = 546 + layer * 66 - slope * 140
                    + (float) (Math.sin(x * .021 + phase) * 25 + Math.sin(x * .048 + layer) * 11)
                    + rng.nextFloat() * 10;
                ridge.lineTo(x, y);
                if (layer >= 2 && rng.nextFloat() < .25) {
                    float tree = (16 + rng.nextFloat() * 68) * slope;
                    ridge.lineTo(x + 4, y - tree);
                    ridge.lineTo(x + 10, y);
                }
            }
            ridge.lineTo(600, 816);
            ridge.close();
            p.setColor(layer == 3 ? 0xff070d21 : colors[0]);
            p.setAlpha(65 + layer * 63);
            c.drawPath(ridge, p);
        }
        TextPaint lettering = new TextPaint(Paint.ANTI_ALIAS_FLAG);
        lettering.setColor(Color.WHITE);
        lettering.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        lettering.setLetterSpacing(.035f);
        lettering.setTextSize(76);
        StaticLayout layout;
        do {
            layout = StaticLayout.Builder.obtain(title, 0, title.length(), lettering, 520)
                         .setAlignment(Layout.Alignment.ALIGN_CENTER)
                         .setIncludePad(false)
                         .setMaxLines(4)
                         .setEllipsize(android.text.TextUtils.TruncateAt.END)
                         .build();
            if (layout.getHeight() < 265 || lettering.getTextSize() <= 32)
                break;
            lettering.setTextSize(lettering.getTextSize() - 4);
        } while (true);
        c.translate(40, Math.max(30, 190 - layout.getHeight() / 2f));
        layout.draw(c);
        illustration.endRecording();
    }
}
