package dev.atrix.app;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;

import com.journeyapps.barcodescanner.ScanIntentResult;
import com.journeyapps.barcodescanner.ScanOptions;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.atomic.AtomicReference;

public final class AtrixScanner extends Activity {

    private static final int REQUEST = 1;

    private static final AtomicReference<CountDownLatch> pending = new AtomicReference<>();

    private static final AtomicReference<String> scanned = new AtomicReference<>();

    public static String scan(final Activity activity) throws InterruptedException {
        final CountDownLatch done = new CountDownLatch(1);
        scanned.set(null);
        pending.set(done);
        activity.runOnUiThread(() -> activity.startActivity(new Intent(activity, AtrixScanner.class)));
        done.await();

        return scanned.get();
    }

    private static void release() {
        CountDownLatch done = pending.getAndSet(null);
        if (done != null) {
            done.countDown();
        }
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (state == null) {
            Intent intent = new ScanOptions()
                    .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                    .setPrompt("Scan the QR code in Atrix settings")
                    .setBeepEnabled(false)
                    .setOrientationLocked(false)
                    .createScanIntent(this);
            startActivityForResult(intent, REQUEST);
        }
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (request != REQUEST) {
            super.onActivityResult(request, result, data);
            return;
        }
        scanned.set(ScanIntentResult.parseActivityResult(result, data).getContents());
        release();
        finish();
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        if (isFinishing()) {
            release();
        }
    }

}
