package pl.aridlin.codex;

import android.app.*;
import android.content.*;
import android.content.pm.ServiceInfo;
import android.os.*;
import java.util.*;
import org.json.*;

/** User-visible, opt-in continuity for messages from the paired laptop.
 * Only fixed category labels go to Android. Routes are process-local.
 */
public final class Alerts extends Service {
    private static final String PREF="phone-alerts", STOP="stop", OPEN="open-notice";
    private static final int SERVICE=11;
    private static final Map<String,Route> routes=new LinkedHashMap<>();
    private static int next=100;
    private static final class Route {
        final String chat,channel;
        final int notification;
        Route(String id,String category){
            chat=id;channel=category;notification=++next;
        }
    }
    private NotificationManager manager;
    private Boolean online;

    static boolean enabled(Context ctx){
        return ctx.getSharedPreferences(PREF,0).getBoolean("enabled",false);
    }
    static boolean allowed(Context ctx){
        return ctx.getSystemService(NotificationManager.class).areNotificationsEnabled();
    }
    static void turnOff(Context ctx){
        ctx.getSharedPreferences(PREF,0).edit().clear().apply();
        ctx.stopService(new Intent(ctx,Alerts.class));
        ctx.getSystemService(NotificationManager.class).cancelAll();
        routes.clear();
    }
    static boolean turnOn(Context ctx){
        if(!allowed(ctx))return false;
        try{
            ctx.getSharedPreferences(PREF,0).edit().putBoolean("enabled",true).apply();
            ctx.startForegroundService(new Intent(ctx,Alerts.class));
            return true;
        }catch(RuntimeException e){
            turnOff(ctx);
            return false;
        }
    }
    static String target(Intent intent){
        if(intent==null || !intent.hasExtra(OPEN))return "";
        String token=intent.getStringExtra(OPEN);
        intent.removeExtra(OPEN);
        Route route=routes.remove(token);
        return route==null?"":route.chat;
    }
    private PendingIntent show(int id,String token){
        Intent i=new Intent(this,Main.class).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP|Intent.FLAG_ACTIVITY_CLEAR_TOP);
        if(token!=null)i.putExtra(OPEN,token);
        return PendingIntent.getActivity(this,id,i,PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
    }
    private void channel(String key,String name,int importance){
        NotificationChannel c=new NotificationChannel(key,name,importance);
        c.setShowBadge(!key.equals("link"));
        manager.createNotificationChannel(c);
    }
    @Override public void onCreate(){
        super.onCreate();
        manager=getSystemService(NotificationManager.class);
        channel("link","Laptop connection",NotificationManager.IMPORTANCE_LOW);
        channel("questions","Questions",NotificationManager.IMPORTANCE_HIGH);
        channel("approvals","Permissions",NotificationManager.IMPORTANCE_HIGH);
        channel("results","Task results",NotificationManager.IMPORTANCE_DEFAULT);
    }
    private Notification.Builder base(String channel,String title){
        return new Notification.Builder(this,channel).setSmallIcon(R.drawable.notice)
            .setColor(Press.GREEN).setVisibility(Notification.VISIBILITY_PRIVATE).setContentTitle(title);
    }
    private Notification connectionNotice(boolean linked){
        PendingIntent stop=PendingIntent.getService(this,0,new Intent(this,Alerts.class).setAction(STOP),
            PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
        return base("link","Codex Native").setContentText(linked?"Listening for laptop alerts":"Waiting for laptop connection")
            .setOnlyAlertOnce(true).setOngoing(true).setShowWhen(false).setContentIntent(show(SERVICE,null))
            .addAction(new Notification.Action.Builder(android.graphics.drawable.Icon.createWithResource(this,R.drawable.notice),"Stop alerts",stop).build())
            .build();
    }
    @Override public int onStartCommand(Intent intent,int flags,int startId){
        if(!enabled(this) || !allowed(this) || (intent!=null && STOP.equals(intent.getAction()))){
            disable();
            return START_NOT_STICKY;
        }
        try{
            Notification notice=connectionNotice(Boolean.TRUE.equals(online));
            if(Build.VERSION.SDK_INT>=34)
                startForeground(SERVICE,notice,ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING);
            else startForeground(SERVICE,notice);
            Link.watch(this);
        }catch(RuntimeException e){disable();}
        return START_NOT_STICKY;
    }
    void connection(boolean linked){
        if(Boolean.valueOf(linked).equals(online))return;
        online=linked;
        if(!allowed(this)){disable();return;}
        manager.notify(SERVICE,connectionNotice(linked));
    }
    void accept(JSONObject feed,String visible){
        if(!enabled(this) || !allowed(this)){disable();return;}
        JSONArray events=feed.optJSONArray("events");
        for(int i=0;events!=null && i<events.length();i++){
            JSONObject row=events.optJSONObject(i);
            if(row==null)continue;
            String id=row.optString("chat"), channel=row.optString("category");
            if(id.isEmpty() || id.equals(visible))continue;
            String title;
            switch(channel){
                case "questions":title="Codex has a question";break;
                case "approvals":title="Permission requested".equals(row.optString("title"))?
                    "Permission requested":"Review decision available";break;
                case "results":
                    switch(row.optString("title")){
                        case "Task completed":case "Task failed":case "Goal completed":
                        case "Goal blocked":case "Goal limit reached":case "Chat limit reached":
                        case "Codex disconnected":title=row.optString("title");break;
                        default:title="Task updated";
                    }
                    break;
                default:continue;
            }
            if(channel.equals("results") && (title.equals("Task completed") || title.equals("Task failed")
                    || title.equals("Goal completed") || title.equals("Goal blocked") || title.equals("Codex disconnected"))){
                clear(id,"questions");
                clear(id,"approvals");
            }
            clear(id,channel);
            if(routes.size()>=32){
                Route old=routes.remove(routes.keySet().iterator().next());
                manager.cancel(old.notification);
            }
            Route route=new Route(id,channel);
            String key=UUID.randomUUID().toString();
            routes.put(key,route);
            manager.notify(route.notification,base(channel,title)
                .setContentText("Tap to open the conversation").setAutoCancel(true)
                .setContentIntent(show(route.notification,key)).build());
        }
    }
    static void viewed(Context ctx,String chat){
        if(chat.isEmpty())return;
        NotificationManager manager=ctx.getSystemService(NotificationManager.class);
        routes.values().removeIf(r->{
            if(!r.chat.equals(chat))return false;
            manager.cancel(r.notification);return true;
        });
    }
    private void clear(String id,String category){
        routes.values().removeIf(r->{
            if(!r.chat.equals(id) || !r.channel.equals(category))return false;
            manager.cancel(r.notification);return true;
        });
    }
    void disable(){
        Link.unwatch(this);
        stopForeground(STOP_FOREGROUND_REMOVE);
        turnOff(this);
        stopSelf();
    }
    @Override public void onDestroy(){
        Link.unwatch(this);
        super.onDestroy();
    }
    @Override public IBinder onBind(Intent intent){return null;}
}
