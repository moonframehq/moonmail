use framework "Foundation"
use framework "AppKit"
use scripting additions

on run argv
    set bundleID to "com.c-command.SpamSieve"
    if (current application's NSWorkspace's sharedWorkspace()'s URLForApplicationWithBundleIdentifier:bundleID) is missing value then return "missing"
    set bytes to current application's NSFileHandle's fileHandleWithStandardInput()'s readDataToEndOfFile()
    set sourceText to current application's NSString's alloc()'s initWithData:bytes encoding:(current application's NSUTF8StringEncoding)
    if sourceText is missing value then set sourceText to current application's NSString's alloc()'s initWithData:bytes encoding:(current application's NSISOLatin1StringEncoding)
    set sourceText to sourceText as text
    set operation to item 1 of argv
    try
        with timeout of 120 seconds
            tell application id bundleID
                if operation is "rescore" then return «event mtSSiSSc» given «class Mess»:sourceText, «class bAut»:false, «class bSup»:true
                if operation is "score" then return «event mtSSiSSc» given «class Mess»:sourceText
                if operation is "spam" then
                    «event mtSSaddS» given «class Mess»:sourceText
                else if operation is "good" then
                    «event mtSSaddG» given «class Mess»:sourceText
                end if
            end tell
        end timeout
        return "trained"
    on error number errNum
        return "error " & errNum
    end try
end run
