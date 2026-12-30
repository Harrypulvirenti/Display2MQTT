# Display2MQTT: the first test

About 10 minutes, 5 commands. Each test asks to return automatically.
Steps 1 to 4 have worked once on the real PC.
Step 5 is new.

SCREEN DARK? (read this on your phone)
1. Wait two minutes for the return attempt.
2. Switch the KVM back to this PC. Select this
   PC's input on the monitor. Only press keys
   if you're sure the keyboard controls this PC.
3. Still dark? Press Win+Ctrl+Shift+B and wait.
4. Still dark? Press Win+P, then P, then Enter.
5. Still dark? Restart the PC. The test layout is
   not saved.

BEFORE YOU START
- Save your work. KVM on the PC.
- DisplayPort and HDMI both on (Win+P, Extend).
- Paste this in the address bar of Explorer:
  %LOCALAPPDATA%
  Make a folder Display2MQTT-App there and put the
  files in it. Only you can change files there.
- Open that folder in Explorer, type
  powershell in the address bar, press Enter.
- Windows may warn that the program is unsigned.

1. See your displays

   .\display2mqtt.exe displays list

   Two lines, neither of them "off".

2. Save this setup

   .\display2mqtt.exe config init

   It says "Captured current".

3. Let the program check itself

   .\display2mqtt.exe doctor

   It says "Configuration valid" and three lines
   that end in "valid". If not, stop here.

4. DisplayPort only, for 20 seconds

   .\display2mqtt.exe profiles apply dp_only --temporary 20

   A short black moment, then one display. Don't
   type anything. After 20 seconds check that both are back
   and it says "rolled back". That is a success.

5. To the other computer and back, with the KVM

   Wake the other computer. Have a phone timer
   ready. Paste this as one line and start the
   timer when you press Enter:

   Start-Sleep 10; .\display2mqtt.exe profiles apply hdmi_only --temporary 30; .\display2mqtt.exe profiles apply dp_only --temporary 60

   Within 10 seconds: KVM to the other computer.
   Check whether its picture appears.
   At 55 seconds: KVM back to the PC. Don't touch
   the monitor's own buttons. Check whether the
   PC's picture appears by itself.
   After about 1 minute 45 check for both displays
   and two "rolled back" messages.

DONE
Keep a private record of what you saw in 4 and 5.
Stop if anything differs. Never post raw console
text in public.
