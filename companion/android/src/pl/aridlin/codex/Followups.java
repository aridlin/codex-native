package pl.aridlin.codex;

import android.app.*;
import android.graphics.*;
import android.os.Build;
import android.view.*;
import android.widget.*;
import org.json.*;
import static pl.aridlin.codex.Press.*;
import static pl.aridlin.codex.Main.msg;

/** Only act on the exact queue snapshot the user saw. Never retry writes. */
final class Followups {
    private final Main owner;
    private final Press ui;
    private final Dialog dialog;
    private final TextView notice;
    private final LinearLayout body;
    private final ScrollView scroll;
    private final String page;
    private JSONObject info;
    private int first;
    private boolean stale;
    private Dialog editor;
    private final String session=java.util.UUID.randomUUID().toString();

    Followups(Main owner,Press ui){
        this.owner=owner;this.ui=ui;page=owner.selected;
        dialog=new Dialog(owner,android.R.style.Theme_Material_NoActionBar);
        LinearLayout root=ui.box(false);root.setBackgroundColor(PAPER);
        root.setOnApplyWindowInsetsListener((v,ins)->{
            if(Build.VERSION.SDK_INT>=30){
                Insets a=ins.getInsets(WindowInsets.Type.systemBars()|WindowInsets.Type.displayCutout());
                v.setPadding(a.left+ui.d(12),a.top+ui.d(12),a.right+ui.d(12),a.bottom+ui.d(12));
            }else ui.pad(v,12,12);
            return ins;
        });
        LinearLayout row=ui.box(true);
        ui.fill(row,ui.label("///  QUEUE",17,GREEN));
        row.addView(ui.key("RELOAD",false,()->load(first)));
        TextView close=ui.key("CLOSE",false,dialog::dismiss);
        row.addView(close);((LinearLayout.LayoutParams)close.getLayoutParams()).leftMargin=ui.d(6);
        ui.add(root,row);
        notice=ui.label("Fetching from laptop…",14,MUTE);ui.add(root,notice);
        scroll=new ScrollView(owner);body=ui.box(false);scroll.addView(body);
        root.addView(scroll,new LinearLayout.LayoutParams(-1,0,1));
        dialog.setContentView(root);
        dialog.setOnDismissListener(d->{if(editor!=null)editor.dismiss();owner.closedQueue(this);});
        dialog.show();
    }
    void start(){load(0);}
    void close(){dialog.dismiss();}
    void changed(JSONObject now){
        if(info!=null && (now==null || !info.toString().equals(now.toString()))){
            stale=true;
            notice.setTextColor(ALERT);notice.setText("Queue changed on laptop. Reload to continue.");
        }
    }
    private void load(int offset){
        owner.queueRequest(msg("followups","page",page,"action","list","offset",offset,"session",session));
    }
    private void change(String op,String job,String text){
        if(stale || info==null || !dialog.isShowing()){
            Toast.makeText(owner,"Queue changed. Reload before editing.",Toast.LENGTH_LONG).show();
            return;
        }
        owner.queueRequest(msg("followups","page",page,"action",op,"job",job,"text",text,
            "offset",first,"expected",info,"session",session));
    }
    private void confirm(String question,String action,String id){
        new AlertDialog.Builder(owner).setMessage(question)
            .setPositiveButton("Confirm",(d,i)->change(action,id,""))
            .setNegativeButton("Cancel",null).show();
    }
    void reply(JSONObject req,JSONObject data){
        if(!req.optString("session").equals(session))return;
        if(data.has("error")){
            notice.setTextColor(ALERT);notice.setText(data.optString("error"));
            Toast.makeText(owner,data.optString("error"),Toast.LENGTH_LONG).show();return;
        }
        JSONObject view=data.optJSONObject("queuePage");
        if(view==null)return;
        if(editor!=null)editor.dismiss();
        info=view.optJSONObject("info");first=view.optInt("first");stale=false;
        JSONArray jobs=view.optJSONArray("jobs");
        int count=info.optInt("count");
        boolean locked=info.optBoolean("locked"),armed=info.optBoolean("armed");
        String note=view.optString("note");
        body.removeAllViews();
        notice.setTextColor(locked?ALERT:MUTE);
        notice.setText(!note.isEmpty()?note:locked?"Busy on laptop. Reload after delivery or editing.":
            armed?"Runs in order after each successful turn.":"Paused messages stay on this laptop until started.");
        String heading=count==0?"EMPTY":(armed?"ACTIVE":"PAUSED")+"   /   "+count;
        TextView banner=ui.label(heading,24,PAPER);
        banner.setBackground(ui.new Plate(true,true));ui.pad(banner,14,16);ui.add(body,banner);
        if(!locked){
            LinearLayout actions=ui.box(true);
            if(!armed)ui.fill(actions,ui.key("+  ADD",false,()->edit(null)));
            if(count>0 && armed && info.optBoolean("pause"))
                ui.fill(actions,ui.key("PAUSE QUEUE",false,()->change("pause","","")));
            if(count>0 && !armed && info.optBoolean("resume"))
                ui.fill(actions,ui.key("RESUME",true,()->confirm("Run this queue when the current task succeeds?","resume","")));
            if(count>0 && info.optBoolean("start")){
                String head=jobs.optJSONObject(0).optString("id");
                if(first==0 && !jobs.optJSONObject(0).optBoolean("long"))
                    ui.fill(actions,ui.key("START ALL",true,()->confirm("Start the first message and continue after each successful task?","start",head)));
            }
            if(actions.getChildCount()>0)ui.add(body,actions);
        }
        for(int i=0;i<jobs.length();i++)card(jobs.optJSONObject(i),first+i,count,locked);
        LinearLayout pager=ui.box(true);
        if(first>0)ui.fill(pager,ui.key("‹ PREV",false,()->load(first-1)));
        int next=first+jobs.length();
        if(next<count)ui.fill(pager,ui.key("NEXT ›",false,()->load(next)));
        if(pager.getChildCount()>0)ui.add(body,pager);
        scroll.post(()->scroll.scrollTo(0,0));
    }
    private void card(JSONObject job,int index,int count,boolean locked){
        String id=job.optString("id");
        boolean large=job.optBoolean("long");
        LinearLayout card=ui.box(false);
        card.setBackground(ui.new Plate(false,false));ui.pad(card,12,10);
        ui.add(card,ui.label("MESSAGE   "+(index+1)+" / "+count,13,GREEN));
        String text=job.optString("text");
        if(!text.isEmpty()){
            TextView preview=ui.label(text,16,INK);
            preview.setTypeface(Typeface.MONOSPACE);
            preview.setTextIsSelectable(true);
            ui.add(card,preview);
        }
        JSONArray files=job.optJSONArray("files");
        for(int n=0;n<files.length();n++)ui.add(card,ui.label("+  "+files.optString(n),14,GREEN));
        if(job.optInt("fileCount")>files.length())ui.add(card,ui.label("More attachments on laptop",13,MUTE));
        if(large)ui.add(card,ui.label("Excerpt only. Open the full message on the laptop.",14,ALERT));
        if(!locked){
            if(count>1){
                LinearLayout order=ui.box(true);
                if(index>0)ui.fill(order,ui.key("↑ EARLIER",false,()->change("earlier",id,"")));
                if(index+1<count)ui.fill(order,ui.key("↓ LATER",false,()->change("later",id,"")));
                ui.add(card,order);
            }
            LinearLayout actions=ui.box(true);
            if(!large)ui.fill(actions,ui.key("EDIT",false,()->edit(job)));
            ui.fill(actions,ui.key("REMOVE",false,()->confirm("Remove message "+(index+1)+" from the laptop queue?","remove",id)));
            ui.add(card,actions);
            if(!large && info.optBoolean("steer"))ui.add(card,ui.key("STEER NOW",false,
                ()->confirm("Steer the current task with message "+(index+1)+"?","steer",id)));
            if(!large && info.optBoolean("start"))ui.add(card,ui.key("RUN ONLY THIS",false,
                ()->confirm("Run message "+(index+1)+" and leave the rest paused?","one",id)));
        }
        ui.add(body,card);
    }
    private void edit(JSONObject job){
        LinearLayout form=ui.box(false);form.setBackgroundColor(PAPER);ui.pad(form,14,12);
        boolean add=job==null;
        ui.add(form,ui.label(add?"ADD TO PAUSED QUEUE":"EDIT QUEUED MESSAGE",15,GREEN));
        if(!add && job.optInt("fileCount")>0)ui.add(form,ui.label("Attachments stay with this message.",13,MUTE));
        EditText text=ui.input("Plain text");text.setMinLines(3);
        if(!add){text.setText(job.optString("text"));text.setSelection(text.length());}
        ui.add(form,text);
        Dialog dialog=new Dialog(owner);
        editor=dialog;
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE);
        LinearLayout row=ui.box(true);
        ui.fill(row,ui.key("CANCEL",false,dialog::dismiss));
        ui.fill(row,ui.key("SAVE",true,()->change(add?"add":"edit",add?"":job.optString("id"),text.getText().toString())));
        ui.add(form,row);
        ScrollView s=new ScrollView(owner);s.addView(form);
        dialog.setContentView(s);
        dialog.setOnDismissListener(d->{if(editor==dialog)editor=null;});
        dialog.show();
        dialog.getWindow().setLayout(WindowManager.LayoutParams.MATCH_PARENT,WindowManager.LayoutParams.WRAP_CONTENT);
    }
}
