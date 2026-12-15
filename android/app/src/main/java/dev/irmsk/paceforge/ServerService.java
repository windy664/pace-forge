package dev.irmsk.paceforge;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.Map;

/**
 * 前台服务持有 pace-forge 进程。二进制以 libpace_forge.so 的名字塞进 jniLibs，
 * 这样它落在 nativeLibraryDir 里，Android 10+ 的 W^X 才允许执行；数据放在
 * 应用私有目录，卸载即清，不需要任何存储权限。
 */
public final class ServerService extends Service {
    static final String EXTRA_PORT = "dev.irmsk.paceforge.PORT";
    private static final String CHANNEL = "server";
    private static final String LOG = "server.log";

    private Process process;
    private int port = 9999;

    @Override
    public void onCreate() {
        super.onCreate();
        NotificationChannel channel = new NotificationChannel(
                CHANNEL, "本地服务", NotificationManager.IMPORTANCE_LOW);
        channel.setDescription("pace-forge 本地服务的运行状态");
        getSystemService(NotificationManager.class).createNotificationChannel(channel);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && intent.hasExtra(EXTRA_PORT)) {
            port = intent.getIntExtra(EXTRA_PORT, port);
        }
        startForeground(1, buildNotification());
        if (process == null || !process.isAlive()) {
            spawn();
        }
        return START_NOT_STICKY;
    }

    private void spawn() {
        File binary = new File(getApplicationInfo().nativeLibraryDir, "libpace_forge.so");
        File dir = getFilesDir();
        if (!binary.isFile()) {
            append("missing native binary: " + binary);
            stopSelf();
            return;
        }
        binary.setExecutable(true);
        ProcessBuilder builder = new ProcessBuilder(
                binary.getAbsolutePath(), "web", "127.0.0.1:" + port);
        builder.directory(dir);
        builder.redirectErrorStream(true);
        builder.redirectOutput(ProcessBuilder.Redirect.appendTo(new File(dir, LOG)));
        Map<String, String> env = builder.environment();
        env.put("PACE_FORGE_DATA_DIR", dir.getAbsolutePath());
        env.put("HOME", dir.getAbsolutePath());
        env.put("TMPDIR", getCacheDir().getAbsolutePath());
        try {
            process = builder.start();
        } catch (IOException e) {
            append("spawn failed: " + e);
            stopSelf();
        }
    }

    private Notification buildNotification() {
        PendingIntent open = PendingIntent.getActivity(this, 0,
                new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, CHANNEL)
                .setContentTitle("pace-forge")
                .setContentText("控制台在 127.0.0.1:" + port + " 运行")
                .setSmallIcon(android.R.drawable.ic_dialog_info)
                .setContentIntent(open)
                .setOngoing(true)
                .build();
    }

    private void append(String line) {
        try (FileOutputStream out = new FileOutputStream(new File(getFilesDir(), LOG), true)) {
            out.write((line + "\n").getBytes());
        } catch (IOException ignored) {
            // 日志写不进去时也没有更好的去处，服务自己会停。
        }
    }

    @Override
    public void onDestroy() {
        if (process != null) {
            process.destroy();
            process = null;
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
