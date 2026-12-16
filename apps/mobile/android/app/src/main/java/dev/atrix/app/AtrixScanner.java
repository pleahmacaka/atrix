package dev.atrix.app;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.ImageFormat;
import android.graphics.SurfaceTexture;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.hardware.display.DisplayManager;
import android.media.Image;
import android.media.ImageReader;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.util.Log;
import android.util.Size;
import android.view.Display;
import android.view.Gravity;
import android.view.Surface;
import android.view.TextureView;
import android.view.WindowManager;
import android.widget.FrameLayout;

import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.atomic.AtomicReference;

public final class AtrixScanner extends Activity {

    private static final String TAG = "AtrixScanner";

    private static final int REQUEST_CAMERA = 1;

    private static final AtomicReference<CountDownLatch> pending = new AtomicReference<>();

    private static final AtomicReference<String> scanned = new AtomicReference<>();

    private static final AtomicReference<String> failure = new AtomicReference<>();

    public static synchronized String scan(final Activity activity) throws InterruptedException {
        final CountDownLatch done = new CountDownLatch(1);
        scanned.set(null);
        failure.set(null);
        pending.set(done);
        activity.runOnUiThread(() -> {
            try {
                activity.startActivity(new Intent(activity, AtrixScanner.class));
            } catch (RuntimeException error) {
                Log.w(TAG, "cannot launch the QR scanner", error);
                failure.set("Cannot open the camera");
                release();
            }
        });
        try {
            done.await();
        } catch (InterruptedException error) {
            release();
            throw error;
        }
        String error = failure.get();
        if (error != null) {
            throw new IllegalStateException(error);
        }
        return scanned.get();
    }

    private static void release() {
        CountDownLatch done = pending.getAndSet(null);
        if (done != null) {
            done.countDown();
        }
    }

    private FrameLayout rootView;

    private TextureView previewView;

    private Handler mainHandler;

    private HandlerThread cameraThread;

    private Handler cameraHandler;

    private CameraManager cameraManager;

    private QrDecoder decoder;

    private CameraDevice cameraDevice;

    private CameraCaptureSession captureSession;

    private ImageReader imageReader;

    private Surface previewSurface;

    private StreamConfigurationMap streamMap;

    private int sensorOrientation = 90;

    private int sessionGeneration;

    private boolean opening;

    private boolean active;

    private boolean surfaceReady;

    private boolean permissionGranted;

    private volatile boolean delivered;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_LOCKED);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        mainHandler = new Handler(Looper.getMainLooper());
        cameraThread = new HandlerThread("AtrixScannerCamera");
        cameraThread.start();
        cameraHandler = new Handler(cameraThread.getLooper());
        decoder = new QrDecoder(text -> mainHandler.post(() -> deliver(text, null)));
        cameraManager = (CameraManager) getSystemService(Context.CAMERA_SERVICE);
        rootView = new FrameLayout(this);
        rootView.setBackgroundColor(Color.BLACK);
        previewView = new TextureView(this);
        rootView.addView(previewView, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
        rootView.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> layoutPreview(right - left, bottom - top));
        previewView.setSurfaceTextureListener(new TextureView.SurfaceTextureListener() {
            @Override
            public void onSurfaceTextureAvailable(SurfaceTexture surface, int width, int height) {
                surfaceReady = true;
                startCameraIfReady();
            }

            @Override
            public void onSurfaceTextureSizeChanged(SurfaceTexture surface, int width, int height) {
            }

            @Override
            public boolean onSurfaceTextureDestroyed(SurfaceTexture surface) {
                surfaceReady = false;
                stopCamera();
                return true;
            }

            @Override
            public void onSurfaceTextureUpdated(SurfaceTexture surface) {
            }
        });
        setContentView(rootView);
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            permissionGranted = true;
        } else {
            requestPermissions(new String[] { Manifest.permission.CAMERA }, REQUEST_CAMERA);
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        active = true;
        startCameraIfReady();
    }

    @Override
    protected void onPause() {
        active = false;
        stopCamera();
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        active = false;
        stopCamera();
        if (decoder != null) {
            decoder.shutdown();
        }
        if (cameraThread != null) {
            cameraThread.quitSafely();
        }
        if (isFinishing()) {
            release();
        }
        super.onDestroy();
    }

    @Override
    public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        if (request != REQUEST_CAMERA) {
            return;
        }
        if (results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED) {
            permissionGranted = true;
            startCameraIfReady();
        } else {
            deliver(null, null);
        }
    }

    private void startCameraIfReady() {
        if (!active || !surfaceReady || !permissionGranted || delivered || cameraHandler == null) {
            return;
        }
        cameraHandler.post(this::openCamera);
    }

    private void stopCamera() {
        if (cameraHandler == null) {
            return;
        }
        Handler handler = cameraHandler;
        handler.post(() -> {
            sessionGeneration++;
            releaseCamera();
        });
    }

    private void openCamera() {
        if (opening || cameraDevice != null || delivered) {
            return;
        }
        if (previewView == null || !previewView.isAvailable() || cameraManager == null) {
            return;
        }
        String cameraId = chooseCameraId();
        if (cameraId == null) {
            fail("Camera not found");
            return;
        }
        CameraCharacteristics characteristics;
        try {
            characteristics = cameraManager.getCameraCharacteristics(cameraId);
        } catch (CameraAccessException error) {
            fail("Camera unavailable");
            return;
        }
        Integer orientation = characteristics.get(CameraCharacteristics.SENSOR_ORIENTATION);
        sensorOrientation = orientation != null ? orientation : 90;
        streamMap = characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
        Size size = chooseCaptureSize(streamMap);
        if (size == null) {
            fail("Camera unavailable");
            return;
        }
        final int generation = ++sessionGeneration;
        SurfaceTexture texture = previewView.getSurfaceTexture();
        if (texture != null) {
            texture.setDefaultBufferSize(size.getWidth(), size.getHeight());
        }
        mainHandler.post(() -> layoutPreview(rootView.getWidth(), rootView.getHeight()));
        final ImageReader reader = ImageReader.newInstance(size.getWidth(), size.getHeight(), ImageFormat.YUV_420_888, 4);
        imageReader = reader;
        reader.setOnImageAvailableListener(source -> {
            if (generation != sessionGeneration) {
                return;
            }
            Image image;
            try {
                image = source.acquireLatestImage();
            } catch (IllegalStateException error) {
                return;
            }
            if (image != null) {
                decoder.submit(image);
            }
        }, cameraHandler);
        opening = true;
        try {
            cameraManager.openCamera(cameraId, new CameraDevice.StateCallback() {
                @Override
                public void onOpened(CameraDevice device) {
                    opening = false;
                    if (generation != sessionGeneration || delivered) {
                        device.close();
                        return;
                    }
                    cameraDevice = device;
                    SurfaceTexture texture = previewView == null ? null : previewView.getSurfaceTexture();
                    if (texture == null) {
                        fail("Camera unavailable");
                        return;
                    }
                    final Surface surface = new Surface(texture);
                    previewSurface = surface;
                    try {
                        List<Surface> outputs = Arrays.asList(surface, reader.getSurface());
                        device.createCaptureSession(outputs, new CameraCaptureSession.StateCallback() {
                            @Override
                            public void onConfigured(CameraCaptureSession session) {
                                if (generation != sessionGeneration || delivered) {
                                    session.close();
                                    return;
                                }
                                captureSession = session;
                                try {
                                    CaptureRequest.Builder request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
                                    request.addTarget(surface);
                                    request.addTarget(reader.getSurface());
                                    request.set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO);
                                    request.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON);
                                    Integer afMode = chooseAfMode(characteristics);
                                    if (afMode != null) {
                                        request.set(CaptureRequest.CONTROL_AF_MODE, afMode);
                                    }
                                    session.setRepeatingRequest(request.build(), null, cameraHandler);
                                } catch (CameraAccessException | IllegalStateException error) {
                                    fail("Camera unavailable");
                                }
                            }

                            @Override
                            public void onConfigureFailed(CameraCaptureSession session) {
                                fail("Camera unavailable");
                            }
                        }, cameraHandler);
                    } catch (CameraAccessException | IllegalStateException error) {
                        fail("Camera unavailable");
                    }
                }

                @Override
                public void onDisconnected(CameraDevice device) {
                    device.close();
                    if (cameraDevice == device) {
                        cameraDevice = null;
                    }
                    if (generation == sessionGeneration) {
                        fail("Camera disconnected");
                    }
                }

                @Override
                public void onError(CameraDevice device, int error) {
                    device.close();
                    if (cameraDevice == device) {
                        cameraDevice = null;
                    }
                    if (generation == sessionGeneration) {
                        fail("Camera error");
                    }
                }
            }, cameraHandler);
        } catch (CameraAccessException | SecurityException | IllegalArgumentException error) {
            opening = false;
            releaseCamera();
            fail("Camera unavailable");
        }
    }

    private void releaseCamera() {
        if (captureSession != null) {
            captureSession.close();
            captureSession = null;
        }
        if (cameraDevice != null) {
            cameraDevice.close();
            cameraDevice = null;
        }
        if (imageReader != null) {
            imageReader.close();
            imageReader = null;
        }
        if (previewSurface != null) {
            previewSurface.release();
            previewSurface = null;
        }
        opening = false;
        if (decoder != null) {
            decoder.cancelPending();
        }
    }

    private String chooseCameraId() {
        try {
            String[] ids = cameraManager.getCameraIdList();
            for (String id : ids) {
                CameraCharacteristics characteristics = cameraManager.getCameraCharacteristics(id);
                Integer facing = characteristics.get(CameraCharacteristics.LENS_FACING);
                if (facing != null && facing == CameraCharacteristics.LENS_FACING_BACK) {
                    return id;
                }
            }
            return ids.length > 0 ? ids[0] : null;
        } catch (CameraAccessException error) {
            return null;
        }
    }

    private static Size chooseCaptureSize(StreamConfigurationMap map) {
        if (map == null) {
            return null;
        }
        Size[] sizes = map.getOutputSizes(ImageFormat.YUV_420_888);
        if (sizes == null || sizes.length == 0) {
            return null;
        }
        Size best = null;
        Size smallest = null;
        for (Size size : sizes) {
            if (size == null) {
                continue;
            }
            int longSide = Math.max(size.getWidth(), size.getHeight());
            if (smallest == null || longSide < Math.max(smallest.getWidth(), smallest.getHeight())) {
                smallest = size;
            }
            if (longSide >= 480 && longSide <= 1280) {
                if (best == null) {
                    best = size;
                } else {
                    int bestLong = Math.max(best.getWidth(), best.getHeight());
                    int bestArea = best.getWidth() * best.getHeight();
                    int area = size.getWidth() * size.getHeight();
                    if (longSide > bestLong || (longSide == bestLong && area > bestArea)) {
                        best = size;
                    }
                }
            }
        }
        return best != null ? best : smallest;
    }

    private static Integer chooseAfMode(CameraCharacteristics characteristics) {
        int[] modes = characteristics.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES);
        if (modes == null) {
            return null;
        }
        int[] preferred = new int[] {
            CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE,
            CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_VIDEO,
            CaptureRequest.CONTROL_AF_MODE_AUTO
        };
        for (int candidate : preferred) {
            for (int mode : modes) {
                if (mode == candidate) {
                    return candidate;
                }
            }
        }
        return null;
    }

    private void layoutPreview(int width, int height) {
        if (width <= 0 || height <= 0 || previewView == null) {
            return;
        }
        int relative = (sensorOrientation - displayDegrees() + 360) % 360;
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) previewView.getLayoutParams();
        if (relative == 90 || relative == 270) {
            params.width = height;
            params.height = width;
        } else {
            params.width = width;
            params.height = height;
        }
        params.gravity = Gravity.CENTER;
        previewView.setLayoutParams(params);
        previewView.setRotation(relative);
    }

    private int displayDegrees() {
        DisplayManager displayManager = getSystemService(DisplayManager.class);
        Display display = displayManager == null ? null : displayManager.getDisplay(Display.DEFAULT_DISPLAY);
        int rotation = display != null ? display.getRotation() : Surface.ROTATION_0;
        switch (rotation) {
            case Surface.ROTATION_90:
                return 90;
            case Surface.ROTATION_180:
                return 180;
            case Surface.ROTATION_270:
                return 270;
            default:
                return 0;
        }
    }

    private void fail(String message) {
        if (mainHandler != null) {
            mainHandler.post(() -> deliver(null, message));
        }
    }

    private void deliver(String value, String errorMessage) {
        if (delivered || isDestroyed()) {
            return;
        }
        delivered = true;
        if (errorMessage != null) {
            failure.set(errorMessage);
        }
        if (value != null) {
            scanned.set(value);
        }
        stopCamera();
        release();
        finish();
    }

}
