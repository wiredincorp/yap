namespace MicChain.EngineClient;

/// <summary>The engine answered a request with an error.</summary>
public sealed class EngineException(string code, string message) : Exception(message)
{
    /// <summary>Stable, machine-readable error code from the protocol.</summary>
    public string Code { get; } = code;
}

/// <summary>The connection to the engine was lost or closed.</summary>
public sealed class EngineDisconnectedException(string message, Exception? inner = null)
    : IOException(message, inner);

/// <summary>The engine could not be found, started, or reached.</summary>
public sealed class EngineStartException(string message, Exception? inner = null)
    : Exception(message, inner);
