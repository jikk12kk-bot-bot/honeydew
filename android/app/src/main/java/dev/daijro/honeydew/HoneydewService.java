package dev.daijro.honeydew;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.graphics.drawable.Icon;
import android.os.Build;
import android.os.IBinder;
import android.os.Process;

// Keeps the app running in the background while the song plays, an export renders or MCP is kept running (Settings),
// as FL Studio Mobile does: Android stops or freezes a background app that has no foreground service.
// HoneydewActivity.onPause starts it when there is something to keep doing, onResume stops it. Its notification
// brings the app back, and its Stop stops the song (and the service, unless an export or MCP still needs it).
public final class HoneydewService extends Service {
    private static final String CHANNEL = "background";
    private static final int ID = 1;
    private static final String STOP = "dev.daijro.honeydew.STOP";

    // The song stops at once; true when the service should stay (an export renders, or MCP is kept running).
    private static native boolean onStopPressed();

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && STOP.equals(intent.getAction())) {
            boolean stay;
            try {
                stay = onStopPressed();
            } catch (UnsatisfiedLinkError e) {
                stay = false;
            }
            if (!stay) {
                stopSelf();
                return START_NOT_STICKY;
            }
        }
        NotificationManager manager = getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel(
                CHANNEL, "Playing in the background", NotificationManager.IMPORTANCE_LOW));
        Intent open = getPackageManager().getLaunchIntentForPackage(getPackageName());
        PendingIntent tap = open == null ? null : PendingIntent.getActivity(
                this, 0, open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent stop = PendingIntent.getService(this, 1,
                new Intent(this, HoneydewService.class).setAction(STOP),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification notification = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(getApplicationInfo().icon)
                .setContentTitle(getPackageManager().getApplicationLabel(getApplicationInfo()))
                .setContentText("Running in the background")
                .setContentIntent(tap)
                .addAction(new Notification.Action.Builder(
                        Icon.createWithResource(this, android.R.drawable.ic_media_pause), "Stop", stop).build())
                .setOngoing(true)
                .build();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
        } else {
            startForeground(ID, notification);
        }
        return START_NOT_STICKY;
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    // Swiped away from the recent apps: the app closes, as it did without the service (its changes were kept when it
    // left the screen).
    @Override
    public void onTaskRemoved(Intent rootIntent) {
        stopSelf();
        Process.killProcess(Process.myPid());
    }
}
