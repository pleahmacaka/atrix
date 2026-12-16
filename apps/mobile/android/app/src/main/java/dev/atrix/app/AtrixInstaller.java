package dev.atrix.app;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;

import androidx.core.content.FileProvider;

import java.io.File;

public final class AtrixInstaller {

    private AtrixInstaller() {
    }

    public static String folder(final Activity activity) {
        return new File(activity.getCacheDir(), "updates").getAbsolutePath();
    }

    public static void install(final Activity activity, final String path) {
        final String authority = activity.getPackageName() + ".updates";
        final Uri uri = FileProvider.getUriForFile(activity, authority, new File(path));
        final Intent intent = new Intent(Intent.ACTION_VIEW)
                .setDataAndType(uri, "application/vnd.android.package-archive")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
        activity.runOnUiThread(() -> activity.startActivity(intent));
    }

}
