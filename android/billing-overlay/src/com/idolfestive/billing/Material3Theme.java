package com.idolfestive.billing;

import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.os.Build;
import android.util.TypedValue;

/**
 * Verified Material 3 rose/plum Light and Dark palette (WCAG AA normal text >= 6.79:1)
 * matching the approved adaptive two-pane Private Exchange overlay design.
 */
final class Material3Theme {
    final boolean isDark;

    final int bgPanel;
    final int bgSurface;
    final int bgSurfaceHigh;
    final int ink;
    final int inkMuted;
    final int inkSurfaceMuted;
    final int outline;
    final int outlineSubtle;
    final int accent;
    final int onAccent;
    final int accentTint;
    final int onAccentTint;
    final int accentRipple;
    final int surfaceRipple;
    final int successBg;
    final int successInk;
    final int errorBg;
    final int errorInk;
    final int backdropColor;

    private Material3Theme(boolean dark) {
        this.isDark = dark;
        if (dark) {
            this.bgPanel = 0xFF1F181B;
            this.bgSurface = 0xFF2B2125;
            this.bgSurfaceHigh = 0xFF362A2F;
            this.ink = 0xFFF5ECEF;
            this.inkMuted = 0xFFCDBDC3;
            this.inkSurfaceMuted = 0xFFD8C9CE;
            this.outline = 0xFF8D7B82;
            this.outlineSubtle = 0xFF473A40;
            this.accent = 0xFFFFB1C5;
            this.onAccent = 0xFF3B091D;
            this.accentTint = 0xFF4A1E31;
            this.onAccentTint = 0xFFFFD9E3;
            this.accentRipple = 0x333B091D;
            this.surfaceRipple = 0x26FFFFFF;
            this.successBg = 0xFF163B27;
            this.successInk = 0xFF9CE3B8;
            this.errorBg = 0xFF4A1822;
            this.errorInk = 0xFFFFC5CE;
            this.backdropColor = 0x94120A0E;
        } else {
            this.bgPanel = 0xFFFFFFFF;
            this.bgSurface = 0xFFF6EEF1;
            this.bgSurfaceHigh = 0xFFEDE2E7;
            this.ink = 0xFF1F191C;
            this.inkMuted = 0xFF5D4F55;
            this.inkSurfaceMuted = 0xFF56474D;
            this.outline = 0xFF7B6B71;
            this.outlineSubtle = 0xFFD8CBD0;
            this.accent = 0xFFA82453;
            this.onAccent = 0xFFFFFFFF;
            this.accentTint = 0xFFFBE6EE;
            this.onAccentTint = 0xFF5D112C;
            this.accentRipple = 0x33FFFFFF;
            this.surfaceRipple = 0x1F1F191C;
            this.successBg = 0xFFE3F5EA;
            this.successInk = 0xFF14532D;
            this.errorBg = 0xFFFDE8EC;
            this.errorInk = 0xFF7F1D2D;
            this.backdropColor = 0x8C120A0E;
        }
    }

    static Material3Theme fromContext(Context ctx) {
        int uiMode = ctx.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        return new Material3Theme(uiMode == Configuration.UI_MODE_NIGHT_YES);
    }

    static int dp(Context ctx, float dpValue) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, dpValue, ctx.getResources().getDisplayMetrics()));
    }

    static float dpF(Context ctx, float dpValue) {
        return TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, dpValue, ctx.getResources().getDisplayMetrics());
    }

    static Drawable roundedBox(int fillColor, int strokeColor, int strokePx, float radiusPx) {
        GradientDrawable d = new GradientDrawable();
        d.setShape(GradientDrawable.RECTANGLE);
        d.setColor(fillColor);
        d.setCornerRadius(radiusPx);
        if (strokePx > 0) {
            d.setStroke(strokePx, strokeColor);
        }
        return d;
    }

    static Drawable topRoundedBox(int fillColor, int strokeColor, int strokePx, float topRadiusPx) {
        GradientDrawable d = new GradientDrawable();
        d.setShape(GradientDrawable.RECTANGLE);
        d.setColor(fillColor);
        d.setCornerRadii(new float[] {
                topRadiusPx, topRadiusPx,
                topRadiusPx, topRadiusPx,
                0f, 0f,
                0f, 0f
        });
        if (strokePx > 0) {
            d.setStroke(strokePx, strokeColor);
        }
        return d;
    }

    static Drawable rippleRounded(
            int fillColor, int strokeColor, int strokePx, float radiusPx, int rippleColor) {
        Drawable content = roundedBox(fillColor, strokeColor, strokePx, radiusPx);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            GradientDrawable mask = new GradientDrawable();
            mask.setShape(GradientDrawable.RECTANGLE);
            mask.setColor(0xFFFFFFFF);
            mask.setCornerRadius(radiusPx);
            return new RippleDrawable(ColorStateList.valueOf(rippleColor), content, mask);
        }
        return content;
    }

    static final int ICON_CARD = 1;
    static final int ICON_CLOSE = 2;
    static final int ICON_CHECK = 3;
    static final int ICON_WARN = 4;
    static final int ICON_ERROR = 5;

    static Drawable vectorIcon(Context ctx, int kind, int color, float sizeDp) {
        return new VectorIconDrawable(kind, color, dp(ctx, sizeDp), dpF(ctx, 1.9f));
    }

    static Drawable radioIndicator(Context ctx, boolean checked, int accentColor, int outlineColor) {
        return new RadioIndicatorDrawable(checked, accentColor, outlineColor, dp(ctx, 20));
    }

    private static final class VectorIconDrawable extends Drawable {
        private final int kind;
        private final int sizePx;
        private final Paint paint;

        VectorIconDrawable(int kind, int color, int sizePx, float strokeWidth) {
            this.kind = kind;
            this.sizePx = sizePx;
            this.paint = new Paint(Paint.ANTI_ALIAS_FLAG);
            this.paint.setColor(color);
            this.paint.setStyle(Paint.Style.STROKE);
            this.paint.setStrokeWidth(strokeWidth);
            this.paint.setStrokeCap(Paint.Cap.ROUND);
            this.paint.setStrokeJoin(Paint.Join.ROUND);
        }

        @Override
        public int getIntrinsicWidth() {
            return sizePx;
        }

        @Override
        public int getIntrinsicHeight() {
            return sizePx;
        }

        @Override
        public void draw(Canvas canvas) {
            Rect b = getBounds();
            float w = b.width() > 0 ? b.width() : sizePx;
            float h = b.height() > 0 ? b.height() : sizePx;
            float s = Math.min(w, h) / 24f;
            float ox = b.left + (w - 24f * s) * 0.5f;
            float oy = b.top + (h - 24f * s) * 0.5f;

            switch (kind) {
                case ICON_CARD: {
                    RectF r = new RectF(ox + 3f * s, oy + 5f * s, ox + 21f * s, oy + 19f * s);
                    canvas.drawRoundRect(r, 3f * s, 3f * s, paint);
                    canvas.drawLine(ox + 3f * s, oy + 10f * s, ox + 21f * s, oy + 10f * s, paint);
                    canvas.drawLine(ox + 7f * s, oy + 15f * s, ox + 12f * s, oy + 15f * s, paint);
                    break;
                }
                case ICON_CLOSE: {
                    canvas.drawLine(ox + 6f * s, oy + 6f * s, ox + 18f * s, oy + 18f * s, paint);
                    canvas.drawLine(ox + 18f * s, oy + 6f * s, ox + 6f * s, oy + 18f * s, paint);
                    break;
                }
                case ICON_CHECK: {
                    canvas.drawCircle(ox + 12f * s, oy + 12f * s, 9.5f * s, paint);
                    Path p = new Path();
                    p.moveTo(ox + 8f * s, oy + 12.5f * s);
                    p.lineTo(ox + 11f * s, oy + 15.5f * s);
                    p.lineTo(ox + 16.5f * s, oy + 9.5f * s);
                    canvas.drawPath(p, paint);
                    break;
                }
                case ICON_WARN: {
                    Path p = new Path();
                    p.moveTo(ox + 12f * s, oy + 3.5f * s);
                    p.lineTo(ox + 21f * s, oy + 19.5f * s);
                    p.lineTo(ox + 3f * s, oy + 19.5f * s);
                    p.close();
                    canvas.drawPath(p, paint);
                    canvas.drawLine(ox + 12f * s, oy + 9.5f * s, ox + 12f * s, oy + 13.5f * s, paint);
                    canvas.drawPoint(ox + 12f * s, oy + 16.8f * s, paint);
                    break;
                }
                case ICON_ERROR:
                default: {
                    canvas.drawCircle(ox + 12f * s, oy + 12f * s, 9.5f * s, paint);
                    canvas.drawLine(ox + 12f * s, oy + 8f * s, ox + 12f * s, oy + 12.5f * s, paint);
                    canvas.drawPoint(ox + 12f * s, oy + 16f * s, paint);
                    break;
                }
            }
        }

        @Override
        public void setAlpha(int alpha) {
            paint.setAlpha(alpha);
        }

        @Override
        public void setColorFilter(ColorFilter colorFilter) {
            paint.setColorFilter(colorFilter);
        }

        @Override
        public int getOpacity() {
            return PixelFormat.TRANSLUCENT;
        }
    }

    private static final class RadioIndicatorDrawable extends Drawable {
        private final boolean checked;
        private final int sizePx;
        private final Paint ringPaint;
        private final Paint dotPaint;

        RadioIndicatorDrawable(boolean checked, int accentColor, int outlineColor, int sizePx) {
            this.checked = checked;
            this.sizePx = sizePx;
            this.ringPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
            this.ringPaint.setStyle(Paint.Style.STROKE);
            this.ringPaint.setStrokeWidth(Math.max(2f, sizePx * 0.1f));
            this.ringPaint.setColor(checked ? accentColor : outlineColor);

            this.dotPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
            this.dotPaint.setStyle(Paint.Style.FILL);
            this.dotPaint.setColor(accentColor);
        }

        @Override
        public int getIntrinsicWidth() {
            return sizePx;
        }

        @Override
        public int getIntrinsicHeight() {
            return sizePx;
        }

        @Override
        public void draw(Canvas canvas) {
            Rect b = getBounds();
            float cx = b.exactCenterX();
            float cy = b.exactCenterY();
            float r = Math.min(b.width(), b.height()) * 0.42f;
            canvas.drawCircle(cx, cy, r, ringPaint);
            if (checked) {
                canvas.drawCircle(cx, cy, r * 0.52f, dotPaint);
            }
        }

        @Override
        public void setAlpha(int alpha) {
            ringPaint.setAlpha(alpha);
            dotPaint.setAlpha(alpha);
        }

        @Override
        public void setColorFilter(ColorFilter colorFilter) {
            ringPaint.setColorFilter(colorFilter);
            dotPaint.setColorFilter(colorFilter);
        }

        @Override
        public int getOpacity() {
            return PixelFormat.TRANSLUCENT;
        }
    }
}
