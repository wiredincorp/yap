/*
 * Calls a VST3 IAudioProcessor::process inside a structured exception handler,
 * so an access violation (or any other SEH exception) raised by a plugin on the
 * audio thread is contained to that plugin instead of ending the engine.
 *
 * The plugin is called directly from the __try block: no Rust frames lie
 * between the handler and the plugin's code, so unwinding never crosses Rust.
 * Exceptions the plugin handles itself never reach this filter.
 */

#include <excpt.h>
#include <malloc.h>

#define YAP_STACK_OVERFLOW 0xC00000FDUL

typedef int (*yap_process_fn)(void *self, void *data);

static int yap_filter(unsigned long code, unsigned long *out)
{
    *out = code ? code : 1UL;
    return EXCEPTION_EXECUTE_HANDLER;
}

/* Returns 0 when the call returned normally (its tresult in *result), or the
 * exception code that ended it. */
unsigned long yap_guarded_process(void *process, void *self, void *data, int *result)
{
    unsigned long code = 0;
    __try {
        *result = ((yap_process_fn)process)(self, data);
    } __except (yap_filter(GetExceptionCode(), &code)) {
        if (code == YAP_STACK_OVERFLOW) {
            /* Restore the guard page so a later overflow is caught too. */
            _resetstkoflw();
        }
    }
    return code;
}
