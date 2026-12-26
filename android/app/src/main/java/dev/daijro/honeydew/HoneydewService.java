package dev.daijro.honeydew;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.graphics.drawable.Icon;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.os.Build;
import android.os.IBinder;
import android.os.Process;

// Keeps the app running in the background while the song plays, an export renders or MCP is kept running (Settings),
// as FL Studio Mobile does: Android stops or freezes a background app that has no foreground service.
// HoneydewActivity.onPause starts it when there is something to keep doing, onResume stops it. Its media notification
// shows the song's title, the playhead and the song's length (a slider the user can seek with), and brings the app
// back when tapped. Its Play/Pause button and slider go to the app as commands; its Stop stops the song, keeps the
// playhead for the project's next open, and stops the service (unless an export or MCP still needs it).
public final class HoneydewService extends Service {
    private static final String CHANNEL = "background";
    private static final int ID = 1;
    private static final String STOP = "dev.daijro.honeydew.STOP";
    private static final String TOGGLE = "dev.daijro.honeydew.TOGGLE";
    // The app's commands, as the Rust side reads them (media_notice::Command::from_code).
    private static final int COMMAND_PLAY = 0;
    private static final int COMMAND_PAUSE = 1;
    private static final int COMMAND_SEEK = 2;

    // The song stops at once; true when the service should stay (an export renders, or MCP is kept running).
    private static native boolean onStopPressed();
    // The notification asked for a command: Play, Pause or a seek to `value` milliseconds.
    private static native void onMediaCommand(int code, long value);

    // The running service, for the Activity's updates (null while stopped).
    private static HoneydewService running;

    private MediaSession session;
    private boolean playing;
    private long position;
    private long duration;
    private String title = "";

    @Override
    public void onCreate() {
        super.onCreate();
        running = this;
        session = new MediaSession(this, "Honeydew");
        session.setCallback(new MediaSession.Callback() {
            @Override
            public void onPlay() {
                command(COMMAND_PLAY, 0);
            }

            @Override
            public void onPause() {
                command(COMMAND_PAUSE, 0);
            }

            @Override
            public void onSeekTo(long pos) {
                command(COMMAND_SEEK, pos);
            }
        });
        session.setActive(true);
    }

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
        if (intent != null && TOGGLE.equals(intent.getAction())) {
            command(playing ? COMMAND_PAUSE : COMMAND_PLAY, 0);
        }
        NotificationManager manager = getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel(
                CHANNEL, "Playing in the background", NotificationManager.IMPORTANCE_LOW));
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(ID, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
        } else {
            startForeground(ID, notification());
        }
        return START_NOT_STICKY;
    }

    // The Activity shows the transport (the song playing or not, its playhead and length in milliseconds, its title).
    static void update(boolean playing, long position, long duration, String title) {
        HoneydewService service = running;
        if (service != null) {
            service.show(playing, position, duration, title);
        }
    }

    private void show(boolean playing, long position, long duration, String title) {
        this.playing = playing;
        this.position = position;
        this.duration = duration;
        this.title = title == null ? "" : title;
        if (session != null) {
            session.setMetadata(new MediaMetadata.Builder()
                    .putString(MediaMetadata.METADATA_KEY_TITLE, this.title)
                    .putLong(MediaMetadata.METADATA_KEY_DURATION, duration)
                    .build());
            session.setPlaybackState(new PlaybackState.Builder()
                    .setActions(PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE
                            | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_SEEK_TO)
                    .setState(playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED,
                            position, playing ? 1f : 0f)
                    .build());
        }
        NotificationManager manager = getSystemService(NotificationManager.class);
        manager.notify(ID, notification());
    }

    private Notification notification() {
        Intent open = getPackageManager().getLaunchIntentForPackage(getPackageName());
        PendingIntent tap = open == null ? null : PendingIntent.getActivity(
                this, 0, open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent toggle = PendingIntent.getService(this, 2,
                new Intent(this, HoneydewService.class).setAction(TOGGLE),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent stop = PendingIntent.getService(this, 1,
                new Intent(this, HoneydewService.class).setAction(STOP),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification.Builder builder = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(getApplicationInfo().icon)
                .setContentTitle(title.isEmpty() ? getPackageManager().getApplicationLabel(getApplicationInfo()) : title)
                .setContentText(playing ? "Playing in the background" : "Paused")
                .setContentIntent(tap)
                .addAction(new Notification.Action.Builder(
                        Icon.createWithResource(this, playing ? android.R.drawable.ic_media_pause
                                : android.R.drawable.ic_media_play),
                        playing ? "Pause" : "Play", toggle).build())
                .addAction(new Notification.Action.Builder(
                        Icon.createWithResource(this, android.R.drawable.ic_menu_close_clear_cancel),
                        "Stop", stop).build())
                .setOngoing(true)
                .setVisibility(Notification.VISIBILITY_PUBLIC);
        if (session != null) {
            builder.setStyle(new Notification.MediaStyle()
                    .setMediaSession(session.getSessionToken())
                    .setShowActionsInCompactView(0, 1));
        }
        return builder.build();
    }

    private static void command(int code, long value) {
        try {
            onMediaCommand(code, value);
        } catch (UnsatisfiedLinkError e) {
            // The native library is not loaded (the service started without the app): nothing to command.
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onDestroy() {
        if (session != null) {
            session.setActive(false);
            session.release();
            session = null;
        }
        running = null;
        super.onDestroy();
    }

    // Swiped away from the recent apps: the app closes, as it did without the service (its changes were kept when it
    // left the screen).
    @Override
    public void onTaskRemoved(Intent rootIntent) {
        stopSelf();
        Process.killProcess(Process.myPid());
    }
}
