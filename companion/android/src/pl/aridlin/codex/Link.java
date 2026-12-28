package pl.aridlin.codex;

import android.os.Handler;
import android.os.Looper;
import java.util.concurrent.*;
import org.json.JSONObject;

/** One authenticated stream for the UI and the optional notification service.
 * Background polls only request event metadata. Never replay a command.
 */
final class Link {
    private static final Handler ui=new Handler(Looper.getMainLooper());
    private static Link active;
    private static Main screen;
    private static Alerts watcher;
    private final Pair pair;
    private final BlockingQueue<JSONObject> commands=new ArrayBlockingQueue<>(1);
    private final Thread worker;
    private volatile boolean closed,interactive;
    private volatile Tunnel live;
    private volatile String page="",cursor="";
    private volatile int view;
    private boolean connected;
    private String label="○  CONNECTING";

    private Link(Pair p){
        pair=p;
        worker=new Thread(this::loop,"phone-link");
    }
    static void attach(Main m,Pair p,boolean restart){
        if(active!=null && (restart || !p.token.equals(active.pair.token)))close();
        screen=m;
        boolean fresh=active==null;
        if(fresh)active=new Link(p);
        active.page=m.selected;
        active.view++;
        active.interactive=true;
        m.linkStatus(active.label,active.connected);
        if(fresh)active.worker.start();
    }
    static void detach(Main m){
        if(screen!=m)return;
        screen=null;
        if(active==null)return;
        active.interactive=false;
        active.view++;
        active.page="";
        if(watcher==null)close();
    }
    static void watch(Alerts service){
        watcher=service;
        if(active!=null)service.connection(active.connected);
    }
    static void unwatch(Alerts service){
        if(watcher!=service)return;
        watcher=null;
        if(screen==null)close();
    }
    static void close(){
        Link old=active;
        active=null;
        screen=null;
        if(old==null)return;
        old.closed=true;
        old.worker.interrupt();
        Tunnel t=old.live;
        if(t!=null)t.close();
    }
    static void page(Main sender){
        if(active!=null && screen==sender){
            active.page=sender.selected;
            active.view++;
        }
    }
    static boolean submit(Main sender,JSONObject action){
        return active!=null && sender==screen && active.connected && active.commands.offer(action);
    }
    private void post(Runnable action){
        ui.post(()->{if(this==active)action.run();});
    }
    private void status(String text,boolean online){
        label=text;
        connected=online;
        if(screen!=null)screen.linkStatus(text,online);
        if(watcher!=null)watcher.connection(online);
    }
    private void loop(){
        int failures=0;
        boolean paired=false;
        while(!closed){
            try(Tunnel t=new Tunnel()){
                live=t;
                if(closed)return;
                t.open(pair);
                JSONObject hello=t.exchange(Main.msg("hello","invite",paired?"":pair.invite,"token",pair.token));
                if(hello.optBoolean("denied")){
                    post(()->{
                        status("ACCESS DENIED   /   PAIR AGAIN",false);
                        if(watcher!=null)watcher.disable();
                    });
                    return;
                }
                if(hello.optBoolean("pending")){
                    post(()->{
                        status("○  WAITING FOR CONFIRMATION",false);
                        if(screen!=null)screen.waiting(pair);
                    });
                }else if(hello.optBoolean("paired")){
                    paired=true;
                    failures=0;
                    post(()->status("●  CONNECTED",true));
                    int prior=-1;
                    while(!closed){
                        JSONObject action=commands.poll(interactive?900:3500,TimeUnit.MILLISECONDS);
                        if(closed)return;
                        int ticket=view;
                        String selected=page;
                        boolean visible=interactive;
                        JSONObject req=action!=null?action:visible?
                            Main.msg("state","page",selected,"incremental",prior==ticket,"since",cursor):
                            Main.msg("alerts","since",cursor);
                        prior=ticket;
                        JSONObject answer=t.exchange(req);
                        JSONObject feed=answer.optJSONObject("alerts");
                        if(feed!=null){
                            cursor=feed.optString("cursor");
                            answer.remove("alerts");
                        }
                        post(()->{
                            Main m=screen;
                            if(action==null && feed!=null && watcher!=null){
                                watcher.accept(feed,m==null?"":m.currentThread);
                            }
                            if(m==null || ticket!=view || !visible)return;
                            if(action==null && !answer.optBoolean("unchanged"))m.supportsAlerts=feed!=null;
                            m.reply(req,answer,action!=null);
                        });
                    }
                }
            }catch(Exception e){
                if(closed)return;
                failures++;
                post(()->{
                    commands.clear();
                    status("○  RECONNECTING TO LAPTOP",false);
                });
            }
            try{Thread.sleep(interactive?2300:Math.min(30000,3000L*(1+failures)));}
            catch(InterruptedException e){return;}
        }
    }
}
