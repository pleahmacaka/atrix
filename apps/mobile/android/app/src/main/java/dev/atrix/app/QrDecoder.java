package dev.atrix.app;

import android.media.Image;

import com.google.zxing.BarcodeFormat;
import com.google.zxing.BinaryBitmap;
import com.google.zxing.DecodeHintType;
import com.google.zxing.LuminanceSource;
import com.google.zxing.PlanarYUVLuminanceSource;
import com.google.zxing.ReaderException;
import com.google.zxing.Result;
import com.google.zxing.common.HybridBinarizer;
import com.google.zxing.qrcode.QRCodeReader;

import java.nio.ByteBuffer;
import java.util.Collections;
import java.util.EnumMap;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

final class QrDecoder {

    interface Listener {
        void onDecoded(String text);
    }

    private static final int TARGET_LONG_SIDE = 720;

    private final Listener listener;

    private final QRCodeReader reader = new QRCodeReader();

    private final Map<DecodeHintType, Object> hints = new EnumMap<>(DecodeHintType.class);

    private final ExecutorService worker = Executors.newSingleThreadExecutor(runnable -> {
        Thread thread = new Thread(runnable, "AtrixQrDecoder");
        thread.setPriority(Thread.NORM_PRIORITY);
        return thread;
    });

    private final AtomicReference<Image> pending = new AtomicReference<>();

    private final AtomicBoolean scheduled = new AtomicBoolean();

    private final AtomicBoolean stopped = new AtomicBoolean();

    private byte[] lumaBuffer;

    private byte[] rotateBuffer;

    private int[] sampleX;

    private int sampleWidth;

    private int sampleSourceWidth;

    private int frameIndex;

    QrDecoder(Listener listener) {
        this.listener = listener;
        hints.put(DecodeHintType.CHARACTER_SET, "UTF-8");
        hints.put(DecodeHintType.POSSIBLE_FORMATS, Collections.singletonList(BarcodeFormat.QR_CODE));
    }

    void submit(Image image) {
        if (stopped.get()) {
            closeQuietly(image);
            return;
        }
        Image stale = pending.getAndSet(image);
        if (stale != null) {
            closeQuietly(stale);
        }
        schedule();
    }

    void cancelPending() {
        Image image = pending.getAndSet(null);
        if (image != null) {
            closeQuietly(image);
        }
    }

    void shutdown() {
        stopped.set(true);
        cancelPending();
        worker.shutdownNow();
    }

    private void schedule() {
        if (scheduled.compareAndSet(false, true)) {
            try {
                worker.execute(this::drain);
            } catch (RuntimeException error) {
                scheduled.set(false);
            }
        }
    }

    private void drain() {
        boolean holding = true;
        try {
            while (!stopped.get()) {
                Image image = pending.getAndSet(null);
                if (image == null) {
                    scheduled.set(false);
                    holding = false;
                    if (pending.get() != null && scheduled.compareAndSet(false, true)) {
                        holding = true;
                        continue;
                    }
                    return;
                }
                String text = null;
                try {
                    text = decodeImage(image);
                } catch (RuntimeException error) {
                    text = null;
                } finally {
                    closeQuietly(image);
                }
                if (text != null) {
                    cancelPending();
                    scheduled.set(false);
                    holding = false;
                    if (stopped.compareAndSet(false, true)) {
                        listener.onDecoded(text);
                    }
                    return;
                }
            }
        } finally {
            if (holding) {
                scheduled.set(false);
                if (!stopped.get() && pending.get() != null) {
                    schedule();
                }
            }
        }
    }

    private String decodeImage(Image image) {
        Image.Plane plane = image.getPlanes()[0];
        ByteBuffer buffer = plane.getBuffer();
        int base = buffer.position();
        int rowStride = plane.getRowStride();
        int pixelStride = plane.getPixelStride();
        int srcWidth = image.getWidth();
        int srcHeight = image.getHeight();

        int longSide = Math.max(srcWidth, srcHeight);
        int dstWidth = srcWidth;
        int dstHeight = srcHeight;
        if (longSide > TARGET_LONG_SIDE) {
            float scale = TARGET_LONG_SIDE / (float) longSide;
            dstWidth = Math.max(1, Math.round(srcWidth * scale));
            dstHeight = Math.max(1, Math.round(srcHeight * scale));
        }

        int length = dstWidth * dstHeight;
        if (lumaBuffer == null || lumaBuffer.length != length) {
            lumaBuffer = new byte[length];
        }
        if (sampleX == null || sampleWidth != dstWidth || sampleSourceWidth != srcWidth) {
            sampleX = new int[dstWidth];
            sampleWidth = dstWidth;
            sampleSourceWidth = srcWidth;
            for (int x = 0; x < dstWidth; x++) {
                sampleX[x] = (int) (((2L * x + 1) * srcWidth) / (2L * dstWidth));
            }
        }

        int bytesPerPixel = pixelStride;
        for (int y = 0; y < dstHeight; y++) {
            int sy = (int) (((2L * y + 1) * srcHeight) / (2L * dstHeight));
            int row = base + sy * rowStride;
            int out = y * dstWidth;
            if (bytesPerPixel == 1) {
                for (int x = 0; x < dstWidth; x++) {
                    lumaBuffer[out + x] = buffer.get(row + sampleX[x]);
                }
            } else {
                for (int x = 0; x < dstWidth; x++) {
                    lumaBuffer[out + x] = buffer.get(row + sampleX[x] * bytesPerPixel);
                }
            }
        }

        String text = tryDecode(new PlanarYUVLuminanceSource(lumaBuffer, dstWidth, dstHeight, 0, 0, dstWidth, dstHeight, false));
        if (text != null) {
            return text;
        }

        int phase = frameIndex & 3;
        frameIndex++;

        if ((phase & 1) == 0) {
            LuminanceSource inverted = new PlanarYUVLuminanceSource(lumaBuffer, dstWidth, dstHeight, 0, 0, dstWidth, dstHeight, false).invert();
            return tryDecode(inverted);
        }

        if (rotateBuffer == null || rotateBuffer.length != length) {
            rotateBuffer = new byte[length];
        }
        boolean clockwise = phase == 1;
        int rotatedWidth = dstHeight;
        int rotatedHeight = dstWidth;
        if (clockwise) {
            for (int y = 0; y < dstHeight; y++) {
                int srcRow = y * dstWidth;
                for (int x = 0; x < dstWidth; x++) {
                    rotateBuffer[x * dstHeight + (dstHeight - 1 - y)] = lumaBuffer[srcRow + x];
                }
            }
        } else {
            for (int y = 0; y < dstHeight; y++) {
                int srcRow = y * dstWidth;
                for (int x = 0; x < dstWidth; x++) {
                    rotateBuffer[(dstWidth - 1 - x) * dstHeight + y] = lumaBuffer[srcRow + x];
                }
            }
        }
        return tryDecode(new PlanarYUVLuminanceSource(rotateBuffer, rotatedWidth, rotatedHeight, 0, 0, rotatedWidth, rotatedHeight, false));
    }

    private String tryDecode(LuminanceSource source) {
        try {
            BinaryBitmap bitmap = new BinaryBitmap(new HybridBinarizer(source));
            Result result = reader.decode(bitmap, hints);
            return result.getText();
        } catch (ReaderException error) {
            return null;
        } finally {
            reader.reset();
        }
    }

    private static void closeQuietly(Image image) {
        try {
            image.close();
        } catch (RuntimeException error) {
            return;
        }
    }

}
