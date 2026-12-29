package pl.aridlin.codex;

import android.app.*;
import android.content.*;
import android.graphics.*;
import android.net.Uri;
import android.os.*;
import android.view.*;
import android.widget.*;
import java.io.*;
import org.json.*;
import static pl.aridlin.codex.Press.*;

public final class Main extends Activity {
    private Press ui;
    private LinearLayout root,body,controls;
    private ScrollView scroll;
    private TextView status,title,delivery,modelButton,alertLink;
    private JSONObject picker,submitted,requestedModel;
    private boolean awaiting,unconfirmed;
    private EditText composer;
    private Pair pair;
    String selected="",currentThread="";
    boolean supportsAlerts;
    private String pendingChat="";
    private boolean started,connected,busy;
    private String previous="",phase="",turn="",fileName="",payload="",pendingLink="";
    private int page;
    private byte[] download;
    private Preview preview;
    private Followups queue;
    private TextView queueButton,limitButton;
    private JSONObject budget;
    private JSONArray allowance;
    private Limits limits;
    private void openLimits(){
        if(!connected || busy || awaiting){toast("Waiting for the desktop");return;}
        if(page==1){
            StringBuilder details=new StringBuilder();
            for(int i=0;allowance!=null && i<allowance.length();i++){
                if(i>0)details.append("\n");
                details.append(allowance.optJSONObject(i).optString("detail"));
            }
            new AlertDialog.Builder(this).setTitle("Account allowance").setMessage(details+"\n\nOpen a chat to set its limits.")
                    .setPositiveButton("Close",null).show();
        }else if(page==2 && limits==null && budget!=null)limits=new Limits(this,ui,budget);
    }
    void closeLimits(Limits panel){
        if(panel==limits){limits=null;openPending();}
    }
    void applyLimits(Limits panel,JSONObject req){
        if(panel==limits && selected.equals(req.optString("page")))command(req);
    }
    private void showLimits(JSONObject state,JSONArray windows){
        budget=state;allowance=windows;
        if(limits!=null)limits.changed(state);
        boolean home=page==1;
        if(home?(windows==null || windows.length()==0):budget==null){
            limitButton.setVisibility(View.GONE);return;
        }
        limitButton.setVisibility(View.VISIBLE);
        JSONObject reserve=home?null:state.optJSONObject("reserve");
        JSONObject w=Limits.reading(windows,reserve);
        boolean blocked=!home && state.optBoolean("blocked");
        String label=w==null?"LIMITS":w.optInt("left")+"%";
        limitButton.setText(blocked?"LIMIT":label+(home?" LEFT":" ›"));
        limitButton.setTextColor(blocked?ALERT:GREEN);
        limitButton.setContentDescription((home?"Account allowance":"Chat budget")+
            (blocked?", limit reached":"")+(w==null?"":", "+w.optString("detail")));
    }
    void closedQueue(Followups panel){
        if(panel==queue){queue=null;openPending();}
    }
    void queueRequest(JSONObject request){
        if(queue==null || !selected.equals(request.optString("page")))return;
        if(awaiting){toast("Wait for the laptop to confirm delivery");return;}
        command(request);
    }
    private void openQueue(){
        if(!connected || busy || awaiting){toast("Waiting for the desktop");return;}
        if(queue==null){queue=new Followups(this,ui);queue.start();}
    }
    void closedPreview(Preview p){if(preview==p)preview=null;}
    @Override public void onDestroy(){
        if(preview!=null)preview.dismiss();
        if(queue!=null)queue.close();
        if(limits!=null)limits.close();
        super.onDestroy();
    }
    void saveFile(String name,byte[] bytes){
        download=bytes;
        String mime=android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(
            name.substring(name.lastIndexOf('.')+1).toLowerCase(java.util.Locale.ROOT));
        startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType(mime==null?"application/octet-stream":mime).putExtra(Intent.EXTRA_TITLE,name),2);
    }
    private Drafts drafts;
    private EditText search;
    private JSONArray recent=new JSONArray();
    private JSONObject requestedDraft;
    private String slot="",blob="",sentBlob="";
    private boolean dirty,loadingFile;
    private final Handler timer=new Handler(Looper.getMainLooper());
    private final Runnable saveLater=this::saveDraft;
    private TextView storageWarning;

    @Override public void onCreate(Bundle b) {
        super.onCreate(b);
        ui=new Press(this);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        root=ui.box(false);root.setBackgroundColor(PAPER);
        setContentView(root);
        root.setOnApplyWindowInsetsListener((v,ins)->{
            if (Build.VERSION.SDK_INT>=30) {
                android.graphics.Insets a=ins.getInsets(WindowInsets.Type.systemBars()|WindowInsets.Type.ime()|WindowInsets.Type.displayCutout());
                v.setPadding(ui.d(12)+a.left,ui.d(9)+a.top,ui.d(12)+a.right,ui.d(8)+a.bottom);
            } else ui.pad(v,12,10);
            return ins;
        });
        try { pair=Pair.read(this); } catch(Exception e){toast("Could not unlock saved phone pairing");}
        if(pair!=null)drafts=new Drafts(this,pair,this::storageChanged);
        showHome();
        incoming(getIntent());
    }
    @Override public void onNewIntent(Intent i){super.onNewIntent(i);incoming(i);}
    private void incoming(Intent i) {
        String chat=Alerts.target(i);
        if(!chat.isEmpty() && pair!=null){pendingChat=chat;openPending();}
        if(i==null||i.getData()==null)return;
        String link=i.getDataString(); i.setData(null);
        if(pair!=null){toast("Forget the current laptop before pairing another");return;}
        pendingLink=link;showHome();
    }
    @Override public void onStart(){
        super.onStart();started=true;
        if(pair!=null){
            Link.attach(this,pair,false);
            if(Alerts.enabled(this) && !Alerts.turnOn(this))Alerts.turnOff(this);
        }
    }
    @Override public void onStop(){
        if(preview!=null)preview.pause();
        saveDraft();started=false;Link.detach(this);connected=false;busy=false;
        super.onStop();
    }
    @SuppressWarnings("deprecation")
    @Override public void onBackPressed(){if (page==2)showHome();else super.onBackPressed();}
    private void toast(String text){Toast.makeText(this,text,Toast.LENGTH_LONG).show();}
    private void status(String text,boolean online){
        connected=online;status.setText(text);status.setTextColor(online?GREEN:MUTE);
    }
    private void reset(String heading){
        root.removeAllViews();previous="";
        LinearLayout row=ui.box(true);
        if(page==2)row.addView(ui.key("‹",false,this::showHome));
        title=ui.label(heading,15,INK);title.setMaxLines(1);title.setEllipsize(android.text.TextUtils.TruncateAt.END);
        ui.fill(row,title);
        if(page==2){
            modelButton=ui.key("MODEL",false,this::chooseModel);
            modelButton.setVisibility(View.GONE);
            LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-2,-2);
            lp.setMargins(ui.d(5),0,ui.d(5),0);
            row.addView(modelButton,lp);
        }
        if(pair!=null)row.addView(ui.key("LINK",false,this::manage));
        ui.add(root,row);
        status=ui.label("",12,GREEN);
        budget=null;allowance=null;
        if(page>0){
            LinearLayout task=ui.box(true);
            status.setMaxLines(2);status.setEllipsize(android.text.TextUtils.TruncateAt.END);
            ui.fill(task,status);
            limitButton=ui.key("LIMITS",false,this::openLimits);
            limitButton.setVisibility(View.GONE);
            LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-2,-2);
            lp.setMargins(ui.d(4),0,ui.d(4),0);
            task.addView(limitButton,lp);
            queueButton=ui.key("QUEUE ›",false,this::openQueue);
            queueButton.setVisibility(View.GONE);
            task.addView(queueButton);ui.add(root,task);
        }else ui.add(root,status);
        status(connected?"●  CONNECTED":"○  OFFLINE",connected);
        alertLink=ui.key("ALERT   /   OPEN OTHER CHAT   ›",false,this::followAlert);
        alertLink.setTextColor(ALERT);
        alertLink.setVisibility(View.GONE);ui.add(root,alertLink);
        delivery=ui.label("",13,ALERT);
        delivery.setVisibility(View.GONE);ui.add(root,delivery);
        storageWarning=ui.label("",13,ALERT);
        storageWarning.setVisibility(View.GONE);ui.add(root,storageWarning);
        if(drafts!=null && drafts.failed)showStorageWarning();
        search=null;
        if(page==1){
            search=ui.input("Search chats and drafts");search.setSingleLine(true);
            search.setImeOptions(android.view.inputmethod.EditorInfo.IME_ACTION_DONE);
            search.addTextChangedListener(watch(this::renderHome));
            ui.add(root,search);
        }
        scroll=new ScrollView(this);body=ui.box(false);scroll.addView(body);
        root.addView(scroll,new LinearLayout.LayoutParams(-1,0,1));
        controls=ui.box(false);root.addView(controls);
        composer=null;
    }
    private void banner(String heading){
        TextView hero=ui.label(heading,36,PAPER);
        hero.setTypeface(Typeface.create("sans-serif-black",Typeface.NORMAL));
        hero.setBackground(ui.new Plate(true,true));ui.pad(hero,14,20);ui.add(body,hero);
    }
    private void showHome(){
        if(busy){toast("Waiting for the desktop");return;}
        saveDraft();
        fileName="";payload="";slot="";blob="";sentBlob="";loadingFile=false;requestedDraft=null;
        selected="";currentThread="";Link.page(this);page=pair==null?0:1;reset("///   CODEX  /  NATIVE");
        submitted=null;awaiting=false;unconfirmed=false;picker=null;requestedModel=null;
        if(pair==null){
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
            status("ANDROID    /    COMPANION",false);
            banner("PAIR");
            ui.add(body,ui.label("01    ON YOUR LAPTOP",14,GREEN));
            ui.add(body,ui.label("Open Remote → Android → Pair phone in Codex Native.",16,INK));
            ui.add(body,ui.label("02    ON THIS PHONE",14,GREEN));
            ui.add(body,ui.label("Scan the QR with your camera, or paste the invitation below. Check the six digits on both screens.",16,INK));
            EditText field=ui.input("Paste pairing link");
            field.setText(pendingLink);field.setMaxLines(2);
            field.setInputType(android.text.InputType.TYPE_CLASS_TEXT|android.text.InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD|android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
            ui.add(body,field);
            ui.add(body,ui.key("CONNECT LAPTOP    ›",true,()->{
                try{
                    Pair candidate=new Pair(field.getText().toString().trim());
                    candidate.save(this);
                    pair=candidate;drafts=new Drafts(this,pair,this::storageChanged);pendingLink="";field.setText("");showHome();startLink();
                }catch(IllegalArgumentException e){toast("Use the full Codex Native pairing link");}
                catch(Exception e){toast("Could not save an encrypted pairing");}
            }));
            ui.add(body,ui.label("Pair once. Your phone remembers this laptop until you forget it.",13,MUTE));
        }else{
            renderHome();
            ui.add(controls,ui.key("+   NEW CHAT",true,()->openChat(null,"")));
            if(!pair.invite.isEmpty() && !connected)waiting(pair);
        }
    }
    void waiting(Pair p){
        try{
            body.removeAllViews();banner(p.code());
            ui.add(body,ui.label("CHECK THE CODE",14,GREEN));
            ui.add(body,ui.label("If these digits match the laptop, choose Match & pair there. Keep this screen open.",16,INK));
        }catch(Exception e){toast("Failed to generate code");}
    }
    private void confirm(String text,Runnable run){
        new AlertDialog.Builder(this).setMessage(text).setPositiveButton("Confirm",(d,i)->run.run()).setNegativeButton("Cancel",null).show();
    }
    private void manage(){
        LinearLayout form=ui.box(false);ui.pad(form,15,14);
        form.setBackgroundColor(PAPER);
        Dialog dialog=new Dialog(this);
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE);
        ScrollView s=new ScrollView(this);s.addView(form);dialog.setContentView(s);
        ui.add(form,ui.label("LAPTOP   /   LINK",16,GREEN));
        ui.add(form,ui.label("The pairing survives restarts. To revoke access, choose Forget on the laptop too.",14,INK));
        ui.add(form,ui.key("RECONNECT",false,()->{dialog.dismiss();startLink();}));
        ui.add(form,ui.label("BACKGROUND ALERTS",14,GREEN));
        boolean on=Alerts.enabled(this);
        ui.add(form,ui.label("Keep the laptop link open for questions, permissions and results. Android shows a persistent status. This uses some battery and data.",14,INK));
        ui.add(form,ui.key(on?"TURN OFF ALERTS":"ENABLE ALERTS",!on,()->{
            dialog.dismiss();
            if(on){Alerts.turnOff(this);toast("Background alerts off");return;}
            if(!connected || !supportsAlerts){toast("Connect to a laptop running v0.48.0 or later first");return;}
            if(Build.VERSION.SDK_INT>=33 && checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)
                    !=android.content.pm.PackageManager.PERMISSION_GRANTED){
                requestPermissions(new String[]{android.Manifest.permission.POST_NOTIFICATIONS},48);
            }else enableAlerts();
        }));
        if(on || !Alerts.allowed(this))ui.add(form,ui.key("ANDROID SETTINGS",false,()->{
            dialog.dismiss();
            startActivity(new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE,getPackageName()));
        }));
        ui.add(form,ui.label("Drafts and attachments are saved on this phone. Forgetting the laptop deletes them.",13,MUTE));
        ui.add(form,ui.key("FORGET LAPTOP",false,()->{
            dialog.dismiss();
            confirm("Forget this laptop and delete all phone drafts for it?",()->{
                Alerts.turnOff(this);Link.close();connected=false;busy=false;pendingChat="";supportsAlerts=false;
                try{Pair.forget(this);if(drafts!=null)drafts.forget();drafts=null;recent=new JSONArray();pair=null;composer=null;payload="";fileName="";showHome();}
                catch(Exception e){toast("Could not remove saved pairing");}
            });
        }));
        ui.add(form,ui.key("CLOSE",false,dialog::dismiss));
        dialog.show();
    }
    private void enableAlerts(){
        if(pair==null || !started)return;
        if(!Alerts.turnOn(this)){toast("Allow notifications in Android settings first");return;}
        toast("Background alerts on");
    }
    @Override public void onRequestPermissionsResult(int code,String[] permissions,int[] results){
        super.onRequestPermissionsResult(code,permissions,results);
        if(code==48){
            if(results.length>0 && results[0]==android.content.pm.PackageManager.PERMISSION_GRANTED)enableAlerts();
            else toast("Alerts off. You can enable them later in Link.");
        }
    }

    static JSONObject msg(String op,Object... params){
        try{
            JSONObject o=new JSONObject().put("op",op);
            for(int i=0;i<params.length;i+=2)o.put((String)params[i],params[i+1]);
            return o;
        }catch(JSONException e){throw new IllegalArgumentException(e);}
    }
    private void command(JSONObject o){
        if(!connected || busy){toast(busy?"Waiting for the desktop":"Waiting for the laptop to reconnect");return;}
        busy=Link.submit(this,o);
        if(!busy)toast("Waiting for the desktop");
    }
    private void startLink(){
        if(!started || pair==null)return;
        if(busy){toast("Waiting for the desktop");return;}
        Link.attach(this,pair,true);
    }
    void linkStatus(String text,boolean online){
        if(!online && busy){
            busy=false;toast("Check the chat before retrying. Delivery uncertain.");
        }
        previous="";
        status(text,online);
        openPending();
    }
    private static android.text.TextWatcher watch(Runnable change){
        return new android.text.TextWatcher(){
            public void beforeTextChanged(CharSequence s,int start,int count,int after){}
            public void onTextChanged(CharSequence s,int start,int before,int count){}
            public void afterTextChanged(android.text.Editable s){change.run();}
        };
    }
    private void showStorageWarning(){
        storageWarning.setVisibility(View.VISIBLE);
        storageWarning.setText(drafts.ready?"Draft save failed. Keep the app open and check phone storage.":"Could not unlock drafts. Restart the app before editing.");
    }
    private void storageChanged(){
        if(isDestroyed() || drafts==null)return;
        if(drafts.failed)showStorageWarning();
        else storageWarning.setVisibility(View.GONE);
        if(page==1 && (connected || pair.invite.isEmpty()))renderHome();
        openPending();
    }
    private void saveDraft(){
        timer.removeCallbacks(saveLater);
        if(!dirty || drafts==null || !drafts.ready || slot.isEmpty() || composer==null)return;
        dirty=false;
        if(!hasDraft()){drafts.remove(slot);return;}
        JSONObject snapshot=msg("draft","slot",slot,"page",selected,"thread",currentThread,
            "title",currentThread.isEmpty()?"New chat":title.getText().toString(),
            "text",composer.getText().toString(),"blob",blob,"name",fileName,
            "ticket",submitted==null?"":submitted.optString("ticket"),
            "sentText",submitted==null?"":submitted.optString("text"),
            "sentName",submitted==null?"":submitted.optString("name"),"sentBlob",sentBlob);
        drafts.put(snapshot,payload);
    }
    private void persistNow(){dirty=true;saveDraft();}
    private void restoreDraft(JSONObject entry){
        dirty=false;loadingFile=false;fileName="";blob="";sentBlob="";payload="";
        slot=entry==null?java.util.UUID.randomUUID().toString():entry.optString("slot");
        if(entry!=null){
            title.setText(entry.optString("title","New chat"));
            composer.setText(entry.optString("text"));composer.setSelection(composer.length());
            fileName=entry.optString("name");blob=entry.optString("blob");
            String ticket=entry.optString("ticket");
            if(!ticket.isEmpty()){
                submitted=msg("draft","ticket",ticket,"name",entry.optString("sentName"),"text",entry.optString("sentText"));
                sentBlob=entry.optString("sentBlob");awaiting=true;
                deliveryNote("Checking the previous delivery…",false);
            }
            if(!blob.isEmpty()){
                String expected=blob;
                loadingFile=true;
                drafts.loadFile(blob,value->{
                    if(!blob.equals(expected) || composer==null)return;
                    loadingFile=false;payload=value;buttons();
                    if(value.isEmpty())toast("File unavailable. Remove or replace it before sending.");
                });
            }
            if(!entry.optString("page").equals(selected) || !entry.optString("thread").equals(currentThread))persistNow();
        }
        composer.addTextChangedListener(watch(()->{
            dirty=true;timer.removeCallbacks(saveLater);timer.postDelayed(saveLater,300);
        }));
    }
    private void openChat(JSONObject entry,String id){
        if(!connected || busy || drafts==null || !drafts.ready){
            toast(!connected?"Waiting for the laptop":"Waiting for the app");return;
        }
        requestedDraft=entry;
        if(!id.isEmpty())command(msg("open","id",id));
        else if(entry==null)command(msg("new"));
        else command(msg("new","draftPage",entry.optString("page"),"ticketId",entry.optString("ticket")));
    }
    private static boolean matches(String filter,String text){
        String lower=text.toLowerCase(java.util.Locale.ROOT);
        for(String word:filter.split("\\s+"))if(!lower.contains(word))return false;
        return true;
    }
    private void renderHome(){
        if(page!=1 || drafts==null || search==null)return;
        body.removeAllViews();
        String query=search.getText().toString().trim().toLowerCase(java.util.Locale.ROOT);
        if(query.isEmpty())banner("CHATS");
        int count=0;
        for(JSONObject d:drafts.all()){
            String name=d.optString("title");
            String content=d.optString("text"),file=d.optString("name");
            if(!matches(query,name+" "+content+" "+file))continue;
            if(count++==0)ui.add(body,ui.label("DRAFTS   /   ON THIS PHONE",13,GREEN));
            LinearLayout row=ui.box(true);
            String preview=content.trim().replaceAll("\\s+"," ");
            String prefix=file.isEmpty()?"":"  + "+file;
            TextView item=ui.key(name+prefix+(preview.isEmpty()?"":"\n"+preview),false,
                ()->openChat(d,d.optString("thread")));
            item.setMaxLines(2);item.setEllipsize(android.text.TextUtils.TruncateAt.END);
            item.setGravity(Gravity.START|Gravity.CENTER_VERTICAL);item.setTextColor(INK);
            ui.fill(row,item);
            TextView remove=ui.key("×",false,()->confirm("Delete this draft and its phone attachment?",()->{
                if(!busy && drafts!=null && page==1){drafts.remove(d.optString("slot"));renderHome();}
            }));
            remove.setContentDescription("Delete phone draft");
            row.addView(remove);ui.add(body,row);
        }
        int shown=0;
        if(recent!=null)for(int i=0;i<recent.length();i++){
            JSONObject row=recent.optJSONObject(i);
            String id=row.optString("id"),name=row.optString("name");
            if(!matches(query,name))continue;
            if(shown++==0 && count>0)ui.add(body,ui.label("RECENT   /   LAPTOP",13,GREEN));
            TextView item=ui.key(name,false,()->openChat(null,id));
            item.setGravity(Gravity.START|Gravity.CENTER_VERTICAL);
            item.setMaxLines(2);item.setTextColor(INK);
            String badge=row.optString("badge");
            if(!badge.isEmpty())ui.add(body,ui.label("●  "+badge,12,ALERT));
            ui.add(body,item);
        }
        if(shown+count==0)ui.add(body,ui.label(!query.isEmpty()?"No matching chats or drafts":
            connected?"Start a task on this laptop.":"Waiting for laptop…",15,MUTE));
    }
    private boolean hasDraft(){
        return composer!=null && (composer.length()>0 || !blob.isEmpty());
    }
    private void followAlert(){
        if(!connected || busy || awaiting){toast("Waiting for the desktop");return;}
        saveDraft();
        alertLink.setVisibility(View.GONE);
        openPending(true);
    }
    private void openPending(){openPending(false);}
    private void openPending(boolean switchNow){
        if(limits!=null || queue!=null || preview!=null || !connected || !started || busy || pendingChat.isEmpty() || drafts==null || !drafts.ready)return;
        String id=pendingChat;
        if(!id.equals(currentThread) && (awaiting || (!switchNow && hasDraft()))){
            alertLink.setVisibility(View.VISIBLE);
            return;
        }
        if(alertLink.getVisibility()==View.VISIBLE)return;
        pendingChat="";
        if(!id.equals(currentThread)){requestedDraft=null;command(msg("open","id",id,"fromAlert",!switchNow));}
    }
    void reply(JSONObject req,JSONObject data,boolean action){
        if(action)busy=false;
        display(req,data);
        openPending();
    }
    private void display(JSONObject req,JSONObject data) {
        if(data.optBoolean("unchanged"))return;
        if("budget".equals(req.optString("op"))){
            if(data.has("error")){toast(data.optString("error"));return;}
            if(!data.has("budget")){toast("Budget change not confirmed. Check the laptop.");return;}
            JSONObject next=data.optJSONObject("budget");
            if(limits!=null && limits.matches(req))limits.close();
            showLimits(next,next.optJSONArray("windows"));
            toast(!data.optBoolean("saved")?"Applied until the desktop closes. Could not save.":
                next.optBoolean("blocked")?"Chat limit reached":"Chat limits updated");
            return;
        }
        if("followups".equals(req.optString("op"))){
            if(queue!=null)queue.reply(req,data);
            else if(data.has("error"))toast(data.optString("error"));
            return;
        }
        if(data.has("error")){
            if(req.optString("op").equals("new") || req.optString("op").equals("open"))requestedDraft=null;
            if(req.has("ticket")){
                awaiting=false;unconfirmed=false;submitted=null;
                deliveryNote(data.optString("error"),true);persistNow();
            }else if(!req.optString("op").equals("state"))toast(data.optString("error"));
            else if(page==2){
                if(queue!=null)queue.changed(null);
                showLimits(null,null);
                queueButton.setVisibility(View.GONE);
                status("CHAT CLOSED   /   GO BACK",false);
                if(awaiting) deliveryNote("Check the laptop before retrying. Your text is still here.",true);
                awaiting=false;submitted=null;unconfirmed=false;
            }
            return;
        }
        if(data.has("file")){
            String name=data.optString("name");
            byte[] bytes=android.util.Base64.decode(data.optString("file"),2);
            if(req.optBoolean("view"))preview=new Preview(this,ui,name,bytes);
            else saveFile(name,bytes);
            return;
        }
        if(data.has("open")){
            if(req.optBoolean("fromAlert") && (hasDraft() || awaiting)){
                pendingChat=req.optString("id");
                alertLink.setVisibility(View.VISIBLE);
                return;
            }
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_SECURE);
            saveDraft();
            selected=data.optString("open");
            currentThread=data.isNull("thread")?req.optString("id"):data.optString("thread");
            Link.page(this);
            submitted=null;awaiting=false;unconfirmed=false;sentBlob="";picker=null;requestedModel=null;
            page=2;reset("CODEX");
            composer=ui.input("Ask Codex anything");
            ui.add(controls,composer);phase="";
            restoreDraft(requestedDraft!=null?requestedDraft:drafts.find(currentThread));
            requestedDraft=null;buttons();return;
        }
        if(data.has("receipt")){
            receipt(data.optJSONObject("receipt"));return;
        }
        if(data.optBoolean("accepted")){
            if(req.optString("op").equals("model")){requestedModel=req;previous="";}
            if(req.optString("op").equals("send")||req.optString("op").equals("steer")||req.optString("op").equals("queue")){
                finishDelivery();
            }
            return;
        }
        if(page==2 && !busy && awaiting)receipt(data.optJSONObject("delivery"));
        String fingerprint=data.toString();
        if(previous.equals(fingerprint))return;
        boolean bottom=previous.isEmpty() || body.getHeight()-scroll.getScrollY()-scroll.getHeight()<ui.d(70);
        previous=fingerprint;
        int offset=scroll.getScrollY();
        body.removeAllViews();
        if(page==1){
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_SECURE);
            showLimits(null,data.optJSONArray("allowance"));
            recent=data.optJSONArray("chats");
            renderHome();
            scroll.post(()->scroll.scrollTo(0,offset));
            return;
        }
        if(!data.isNull("thread") && !data.optString("thread").isEmpty()
            && !currentThread.equals(data.optString("thread"))){
            currentThread=data.optString("thread");
            if(hasDraft())persistNow();
        }
        Alerts.viewed(this,currentThread);
        String heading=data.optString("name","Codex");
        if(!heading.contentEquals(title.getText())){
            title.setText(heading);
            if(hasDraft() && !currentThread.isEmpty())persistNow();
        }
        String next=data.optString("phase");
        turn=data.optString("turn");
        if(!next.equals(phase)){phase=next;buttons();}
        picker=data.optJSONObject("picker");
        modelButton.setVisibility(picker==null?View.GONE:View.VISIBLE);
        String model=data.optString("model","DEFAULT");
        if(picker!=null){
            boolean pending=picker.optBoolean("pending");
            modelButton.setText(pending?"WAIT…":"MODEL");
            modelButton.setEnabled(picker.optBoolean("available"));
            modelButton.setAlpha(modelButton.isEnabled()?1f:.55f);
            if(!picker.optString("model").isEmpty())model=picker.optString("model");
            if(!picker.optString("effort").isEmpty())model+=" · "+picker.optString("effort");
            if(!pending && requestedModel!=null){
                boolean match=requestedModel.optString("model").equals(picker.optString("model"))
                        && requestedModel.optString("effort").equals(picker.optString("effort"))
                        && requestedModel.optString("turn").equals(turn);
                toast(match?(turn.isEmpty()?"Saved for new chats":"Applied to this turn"):"Model change was not confirmed");
                requestedModel=null;
            }
        }
        JSONObject caps=data.optJSONObject("budget");
        showLimits(caps,caps==null?null:caps.optJSONArray("windows"));
        JSONObject info=data.optJSONObject("queueInfo");
        if(queue!=null)queue.changed(info);
        queueButton.setVisibility(info==null?View.GONE:View.VISIBLE);
        if(info!=null){
            int count=info.optInt("count");
            boolean paused=count>0 && !info.optBoolean("armed");
            queueButton.setText((paused?"PAUSED ":"QUEUE ")+(count>0?count+" ":"")+"›");
            queueButton.setTextColor(paused?ALERT:GREEN);
            queueButton.setContentDescription("Manage queued messages, "+count);
        }
        status("●  "+phase+(info==null && data.optBoolean("queued")?"  + QUEUED":"")+"   /   "+model,true);
        JSONArray files=data.optJSONArray("files");
        java.util.Map<String,Runnable> previews=new java.util.HashMap<>();
        String pageId=selected;
        for(int i=0;files!=null && i<files.length();i++){
            JSONObject file=files.optJSONObject(i);
            String name=file.optString("name"),id=file.optString("id");
            if(file.optBoolean("user") || Preview.kind(name).equals("FILE"))continue;
            if(previews.containsKey(name))previews.put(name,null);
            else previews.put(name,()->command(msg("download","page",pageId,"file",id,"view",true)));
        }
        JSONArray rows=data.optJSONArray("messages");
        for(int i=0;rows!=null && i<rows.length();i++){
            JSONObject row=rows.optJSONObject(i);
            boolean mine=row.optBoolean("user");
            if(!mine){
                ui.add(body,ui.label("CODEX",13,GREEN));
                Rich.reply(ui,body,row.optString("text"),previews);
                continue;
            }
            TextView t=ui.label(row.optString("text"),16,INK);
            t.setTypeface(Typeface.MONOSPACE);t.setTextIsSelectable(true);t.setLineSpacing(0,1.15f);
            t.setBackground(ui.new Plate(false,false));ui.pad(t,14,12);
            ui.add(body,t);
            ((LinearLayout.LayoutParams)t.getLayoutParams()).leftMargin=ui.d(28);
        }
        for(int i=0;files!=null && i<files.length();i++)fileCard(files.optJSONObject(i));
        JSONObject review=data.optJSONObject("review");
        if(review!=null){
            ui.add(body,ui.label(review.optString("title"),15,ALERT));
            TextView detail=ui.label(review.optString("detail"),14,INK);
            detail.setTextIsSelectable(true);ui.add(body,detail);
            LinearLayout options=ui.box(true);
            for(boolean yes:new boolean[]{false,true}){
                String name=yes?(review.optBoolean("late")?"RETRY":"APPROVE"):"DECLINE";
                ui.fill(options,ui.key(name,false,()->confirm(name+" this exact request?",()->command(msg("review","page",selected,"ref",review.optString("ref"),"yes",yes)))));
            }
            ui.add(body,options);
        }
        JSONObject question=data.optJSONObject("question");
        if(question!=null)ui.add(body,ui.key("ANSWER QUESTION   ›",true,()->ask(question)));
        scroll.post(()->scroll.scrollTo(0,bottom?body.getHeight():offset));
    }

    private void fileCard(JSONObject file){
        String name=file.optString("name"),id=file.optString("id"),kind=Preview.kind(name);
        String caption=file.optString("caption");
        String pageId=selected;
        Runnable view=()->command(msg("download","page",pageId,"file",id,"view",true));
        LinearLayout card=ui.box(false);card.setBackground(ui.new Plate(false,false));ui.pad(card,10,8);
        Bitmap poster=file.optBoolean("inline")?Link.poster(id):null;
        if(poster!=null){
            ImageView image=new ImageView(this);
            image.setImageBitmap(poster);image.setScaleType(ImageView.ScaleType.FIT_CENTER);
            image.setContentDescription("Preview "+name);image.setOnClickListener(v->view.run());
            card.addView(image,new LinearLayout.LayoutParams(-1,ui.d(176)));
        }
        String owner=file.has("user")?(file.optBoolean("user")?"YOU   /   ":"CODEX   /   "):"";
        ui.add(card,ui.label(owner+kind,12,GREEN));
        TextView title=ui.label(caption.isEmpty()?name:caption+"  ·  "+name,15,INK);
        title.setMaxLines(3);title.setEllipsize(android.text.TextUtils.TruncateAt.MIDDLE);ui.add(card,title);
        LinearLayout buttons=ui.box(true);
        if(!kind.equals("FILE"))ui.fill(buttons,ui.key("PREVIEW",false,view));
        ui.fill(buttons,ui.key("↓  SAVE",false,()->command(msg("download","page",pageId,"file",id))));
        card.addView(buttons);ui.add(body,card);
    }

    private void chooseModel(){
        JSONObject menu=picker;
        if(menu==null || !menu.optBoolean("available") || !connected || busy || awaiting)return;
        final boolean liveMode=menu.optBoolean("live");
        final String expectedTurn=turn;
        LinearLayout form=ui.box(false);ui.pad(form,15,14);
        form.setBackgroundColor(PAPER);
        ui.add(form,ui.label(liveMode?"MODEL   /   THIS TURN":"MODEL   /   DEFAULTS",16,GREEN));
        ui.add(form,ui.label(liveMode?"Applies from the next model call.":"Changes this composer and the default for new chats.",14,INK));
        ScrollView s=new ScrollView(this);s.addView(form);
        Dialog dialog=new Dialog(this);
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE);
        dialog.setContentView(s);
        LinearLayout list=ui.box(false);
        ui.add(form,list);
        JSONArray choices=menu.optJSONArray("choices");
        if(choices==null)return;
        String current=menu.optString("model");
        for(int i=liveMode?0:-1;i<choices.length();i++){
            JSONObject m=i<0?msg("default","id","","name","Default model","efforts",new JSONArray()):choices.optJSONObject(i);
            String model=m.optString("id");
            String name=m.optString("name",model);
            ui.add(list,ui.key(name,current.equals(model),()->{
                list.removeAllViews();
                ui.add(list,ui.label(name,16,INK));
                ui.add(list,ui.label("REASONING",13,GREEN));
                JSONArray options=m.optJSONArray("efforts");
                for(int j=-1;j<options.length();j++){
                    String effort=j<0?"":options.optString(j);
                    if(liveMode && current.equals(model) && effort.isEmpty() && !menu.optString("effort").isEmpty())continue;
                    boolean active=current.equals(model) && menu.optString("effort").equals(effort);
                    ui.add(list,ui.key(effort.isEmpty()?"Model default":effort,active,()->{
                        if(!connected || busy || awaiting)return;
                        command(msg("model","page",selected,"turn",expectedTurn,"model",model,"effort",effort,
                            "previousModel",current,"previousEffort",menu.optString("effort")));
                        dialog.dismiss();
                    }));
                }
                ui.add(list,ui.key("‹  MODELS",false,()->{dialog.dismiss();chooseModel();}));
                s.scrollTo(0,0);
            }));
        }
        ui.add(form,ui.key("CANCEL",false,dialog::dismiss));
        dialog.show();
        dialog.getWindow().setLayout((int)(getResources().getDisplayMetrics().widthPixels*.92),-2);
    }

    private void ask(JSONObject q){
        LinearLayout form=ui.box(false);ui.pad(form,15,12);
        JSONArray fields=q.optJSONArray("fields");
        EditText[] entries=new EditText[fields.length()];
        for(int i=0;i<fields.length();i++){
            JSONObject field=fields.optJSONObject(i);
            ui.add(form,ui.label(field.optString("text"),15,INK));
            EditText input=ui.input("Your answer");entries[i]=input;
            JSONArray choices=field.optJSONArray("options");
            for(int j=0;j<choices.length();j++){
                String choice=choices.optString(j);
                ui.add(form,ui.key(choice,false,()->input.setText(choice)));
            }
            ui.add(form,input);
        }
        ScrollView s=new ScrollView(this);s.addView(form);s.setBackgroundColor(PAPER);
        AlertDialog dlg=new AlertDialog.Builder(this).setView(s).setNegativeButton("Cancel",null).setPositiveButton("Answer",null).create();
        dlg.show();
        dlg.getButton(DialogInterface.BUTTON_POSITIVE).setOnClickListener(v->{
            JSONArray answers=new JSONArray();
            for(EditText t:entries){
                if(t.getText().toString().trim().isEmpty()){t.setError("Answer required");return;}
                answers.put(t.getText().toString());
            }
            command(msg("answer","page",selected,"ref",q.optString("ref"),"answers",answers));dlg.dismiss();
        });
    }

    private void buttons(){
        if(composer==null)return;
        controls.removeViews(1,controls.getChildCount()-1);
        if(!fileName.isEmpty())ui.add(controls,ui.key((loadingFile?"Loading · ":payload.isEmpty()?"Missing · ":"")+fileName+"   ×",false,()->{
            fileName="";payload="";blob="";loadingFile=false;buttons();persistNow();
        }));
        LinearLayout row=ui.box(true);
        row.addView(ui.key("+",false,()->startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType("*/*"),1)));
        if("RUNNING".equals(phase)){
            ui.fill(row,ui.key("STEER",true,()->submit("steer")));
            ui.fill(row,ui.key("QUEUE",false,()->submit("queue")));
            ui.fill(row,ui.key("STOP",false,()->command(msg("stop","page",selected,"turn",turn))));
        }else{
            ui.fill(row,ui.key("PLAN",false,()->submit("plan")));
            ui.fill(row,ui.key("SEND  ›",true,()->submit("send")));
        }
        controls.addView(row);
    }
    private void deliveryNote(String text,boolean warn){
        delivery.setText(text);
        delivery.setTextColor(warn?ALERT:MUTE);
        delivery.setVisibility(text.isEmpty()?View.GONE:View.VISIBLE);
    }
    private boolean sameAttachment(){
        return submitted!=null && sentBlob.equals(blob) && fileName.equals(submitted.optString("name"));
    }
    private void finishDelivery(){
        if(composer!=null && sameAttachment()){
            if(submitted.optString("text").equals(composer.getText().toString()))composer.setText("");
            fileName="";payload="";blob="";loadingFile=false;buttons();
        }
        awaiting=false;submitted=null;sentBlob="";unconfirmed=false;
        deliveryNote("",false);persistNow();
    }
    private void receipt(JSONObject r){
        if(!awaiting || submitted==null)return;
        if(r==null || !submitted.optString("ticket").equals(r.optString("ticket"))){
            awaiting=false;submitted=null;
            deliveryNote("Delivery unknown. Check the conversation before sending again.",true);persistNow();
            return;
        }
        switch(r.optString("status")){
            case "pending":deliveryNote("Waiting for Codex to confirm…",false);break;
            case "sent":finishDelivery();break;
            default:
                awaiting=false;unconfirmed=true;
                deliveryNote("Delivery unconfirmed. Check the chat before retrying.",true);
        }
    }
    private void submit(String op){
        if(!connected || busy || awaiting){toast("Waiting for the desktop");return;}
        if(budget!=null && budget.optBoolean("blocked")){openLimits();return;}
        if(loadingFile || (!blob.isEmpty() && payload.isEmpty())){
            toast("Wait for the file or remove it first");return;
        }
        String text=composer.getText().toString();
        if(text.trim().isEmpty()&&payload.isEmpty())return;
        if(unconfirmed){
            if(!sameAttachment()){
                deliveryNote("The attachment changed. Check the unsent draft on the laptop first.",true);
                return;
            }
            boolean edited=!submitted.optString("text").equals(text);
            String prompt=edited?"Update the unsent laptop draft and retry with your edits?":"Retry this message?";
            confirm(prompt+" Check that it did not arrive first.",()->{
                if(connected && !busy && !awaiting && unconfirmed && sameAttachment())
                    sendDraft(op,submitted.optString("ticket"));
            });
        }else sendDraft(op,"");
    }
    private void sendDraft(String op,String previousTicket){
        submitted=msg(op.equals("plan")?"send":op,"page",selected,"turn",turn,
            "text",composer.getText().toString(),"plan",op.equals("plan"),"name",fileName,
            "ticket",java.util.UUID.randomUUID().toString(),"reuse",previousTicket,
            "data",previousTicket.isEmpty()?payload:"");
        sentBlob=blob;awaiting=true;unconfirmed=false;persistNow();
        deliveryNote("Sending to laptop…",false);
        command(submitted);
    }
    @Override public void onActivityResult(int request,int result,Intent intent){
        super.onActivityResult(request,result,intent);
        if(result!=RESULT_OK || intent==null || intent.getData()==null){download=null;return;}
        Uri uri=intent.getData();
        if(!"content".equals(uri.getScheme()))return;
        try{
            if(request==2 && download!=null){
                try(OutputStream out=getContentResolver().openOutputStream(uri)){out.write(download);}
                download=null;toast("File saved");return;
            }
            if(request!=1 || composer==null)return;
            String name="attachment";
            try(android.database.Cursor c=getContentResolver().query(uri,new String[]{"_display_name"},null,null,null)){
                if(c!=null && c.moveToFirst() && !c.isNull(0))name=c.getString(0);
            }
            try(InputStream in=getContentResolver().openInputStream(uri);ByteArrayOutputStream data=new ByteArrayOutputStream()){
                byte[] buf=new byte[32768];int n;
                while((n=in.read(buf))>0){
                    if(data.size()+n>6*1024*1024){toast("Choose a file up to 6 MiB");return;}
                    data.write(buf,0,n);
                }
                if(data.size()==0){toast("Choose a nonempty file");return;}
                payload=android.util.Base64.encodeToString(data.toByteArray(),2);
                blob="file-"+java.util.UUID.randomUUID();loadingFile=false;fileName=name;buttons();persistNow();
            }
        }catch(Exception e){toast("Cannot transfer this file");}
    }
}
